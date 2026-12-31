//! Sony Automagic `info.xml` envelope decryption (AES-128-ECB / 3DES-ECB), digest/MAC
//! verification, and XML rule evaluator over [`open_audioctl_transport::HttpClient`].

use std::cmp::Ordering;
use std::collections::HashMap;
use std::fmt::Write as _;
use std::sync::atomic::AtomicBool;
use std::time::Duration;

use open_audioctl_transport::{HttpClient, HttpRequest};
use openssl::hash::{MessageDigest, hash};
use openssl::symm::{Cipher, Crypter, Mode};
use quick_xml::Reader;
use quick_xml::events::{BytesStart, Event};

use crate::error::SonyError;
use crate::firmware::compare_versions;
use crate::protocol::firmware::SonyFirmwareContext;

/// Official Sony Automagic metadata base URL.
pub const AUTOMAGIC_BASE_URL: &str = "https://info.update.sony.net";

const AUTOMAGIC_REQUEST_TIMEOUT: Duration = Duration::from_secs(20);
const AUTOMAGIC_MAX_XML_BYTES: u64 = 2 * 1024 * 1024;
const AUTOMAGIC_AES_KEY: [u8; 16] = [
    0x4F, 0xA2, 0x79, 0x99, 0xFF, 0xD0, 0x8B, 0x1F, 0xE4, 0xD2, 0x60, 0xD5, 0x7B, 0x6D, 0x3C, 0x17,
];
const AUTOMAGIC_3DES_KEY: [u8; 24] = [0u8; 24];

/// Automagic envelope encryption algorithm (`eaid` header).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AutomagicEncryption {
    /// Plaintext (`ENC0001`).
    None,
    /// Zero-padded Triple-DES ECB (`ENC0002`).
    TripleDesEcb,
    /// Zero-padded AES-128 ECB (`ENC0003`).
    Aes128Ecb,
}

/// Automagic envelope and binary digest algorithm (`daid` header).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AutomagicDigest {
    /// No envelope digest (`HAS0001`).
    None,
    /// Double-MD5 (`HAS0002`).
    Md5,
    /// Double-SHA-1 (`HAS0003`).
    Sha1,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum RuleValueKind {
    Version,
    Plain,
}

struct AutomagicRule {
    key: String,
    value: String,
    operator: String,
}

/// Selected binary firmware distribution from Sony Automagic XML.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AutomagicDistribution {
    /// Advertised firmware version string.
    pub version: String,
    /// HTTPS firmware image URI (`http://` upgraded to `https://`).
    pub uri: String,
    /// Optional MD5 or SHA-1 MAC checksum string.
    pub mac: Option<String>,
    /// Optional exact binary size in bytes.
    pub size: Option<u64>,
}

/// Localized release-note descriptions extracted from `<Descriptions>`.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct AutomagicDescriptions {
    /// Declared `DefaultLang` attribute, if present.
    pub default_lang: Option<String>,
    /// Ordered `(lang, text)` description entries.
    pub entries: Vec<(String, String)>,
}

impl AutomagicDescriptions {
    /// Pick the best release-note description for `preferred_lang` (e.g. `"Russian"` or `"English"`),
    /// falling back to `"English"`, `DefaultLang`, or the first entry.
    #[must_use]
    pub fn select(&self, preferred_lang: &str) -> Option<&str> {
        let find_lang = |target: &str| {
            self.entries
                .iter()
                .find(|(l, _)| l.eq_ignore_ascii_case(target))
                .map(|(_, t)| t.as_str())
        };
        find_lang(preferred_lang)
            .or_else(|| find_lang("English"))
            .or_else(|| self.default_lang.as_deref().and_then(find_lang))
            .or_else(|| self.entries.first().map(|(_, t)| t.as_str()))
    }
}

#[derive(Default)]
struct ApplyConditionBlock {
    rules: Vec<AutomagicRule>,
    binary: Option<AutomagicDistribution>,
    descriptions: AutomagicDescriptions,
}

/// Resolved Sony Automagic firmware distribution and descriptions.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AutomagicUpdate {
    /// Selected binary distribution metadata.
    pub dist: AutomagicDistribution,
    /// Digest algorithm declared by the envelope header.
    pub digest_alg: AutomagicDigest,
    /// All localized descriptions extracted from the matching condition block.
    pub descriptions: AutomagicDescriptions,
}

/// Construct the Automagic `info.xml` URL for `ctx`.
#[must_use]
pub fn automagic_info_url(ctx: &SonyFirmwareContext) -> String {
    format!(
        "{AUTOMAGIC_BASE_URL}/{}/{}/info/info.xml",
        ctx.param.category_id, ctx.param.service_id
    )
}

/// Fetch and evaluate Sony Automagic `info.xml` via `http`.
///
/// # Errors
///
/// Returns [`SonyError`] on HTTP failure, unsupported cipher/digest, checksum mismatch, or XML error.
pub async fn fetch_automagic_update(
    http: &dyn HttpClient,
    ctx: &SonyFirmwareContext,
    cancel: Option<&AtomicBool>,
) -> Result<Option<AutomagicUpdate>, SonyError> {
    let url = automagic_info_url(ctx);
    let mut req = HttpRequest::get(url);
    req.timeout = Some(AUTOMAGIC_REQUEST_TIMEOUT);
    req.max_bytes = Some(AUTOMAGIC_MAX_XML_BYTES);

    let resp = http.send(&req, cancel, None).await?;
    if !(200..=299).contains(&resp.status) {
        return Err(SonyError::Transport(format!(
            "sony automagic server returned http {}",
            resp.status
        )));
    }
    resolve_automagic_payload(&resp.body, ctx)
}

/// Decrypt, verify digest, parse XML, and evaluate Automagic rules for a raw `info.xml` payload.
///
/// # Errors
///
/// Returns [`SonyError`] if the envelope, decryption, digest, UTF-8 decoding, or XML fails.
pub fn resolve_automagic_payload(
    raw: &[u8],
    ctx: &SonyFirmwareContext,
) -> Result<Option<AutomagicUpdate>, SonyError> {
    let (enc, digest_alg, digest, body_raw) = parse_automagic_envelope(raw)?;
    let decrypted = match enc {
        AutomagicEncryption::None => body_raw.to_vec(),
        AutomagicEncryption::TripleDesEcb => {
            decrypt_ecb_nopad(Cipher::des_ede3_ecb(), &AUTOMAGIC_3DES_KEY, body_raw)?
        }
        AutomagicEncryption::Aes128Ecb => {
            decrypt_ecb_nopad(Cipher::aes_128_ecb(), &AUTOMAGIC_AES_KEY, body_raw)?
        }
    };
    verify_automagic_digest(
        digest_alg,
        digest,
        &decrypted,
        &ctx.param.service_id,
        &ctx.param.category_id,
    )?;
    let xml = std::str::from_utf8(&decrypted)
        .map_err(|e| SonyError::Protocol(format!("info.xml contains invalid utf-8: {e}")))?;
    let vars = HashMap::from([
        ("Model", ctx.info.model_name.as_str()),
        ("FirmwareVersion", ctx.info.fw_version.as_str()),
        ("FW_VERSION", ctx.info.fw_version.as_str()),
        ("SerialNo", ctx.param.serial_number.as_str()),
        ("Nation", ctx.param.nation_code.as_str()),
        ("Language", ctx.param.language.as_str()),
        ("UniqueId", ctx.param.unique_id.as_str()),
    ]);
    parse_and_select_automagic_xml(xml, &vars, digest_alg)
}

type AutomagicEnvelope<'a> = (
    AutomagicEncryption,
    AutomagicDigest,
    Option<&'a str>,
    &'a [u8],
);

fn parse_automagic_envelope(raw: &[u8]) -> Result<AutomagicEnvelope<'_>, SonyError> {
    let sep = [
        raw.windows(2).position(|w| w == b"\n\n").map(|i| (i, 2)),
        raw.windows(4)
            .position(|w| w == b"\r\n\r\n")
            .map(|i| (i, 4)),
    ]
    .into_iter()
    .flatten()
    .min_by_key(|(pos, _)| *pos)
    .ok_or_else(|| SonyError::Protocol("missing automagic header separator".to_owned()))?;
    let hdr_text = std::str::from_utf8(&raw[..sep.0])
        .map_err(|e| SonyError::Protocol(format!("invalid automagic headers: {e}")))?;
    let (mut eaid, mut daid, mut digest) = (None, None, None);
    for line in hdr_text.lines() {
        if let Some((k, v)) = line.split_once(':') {
            match k.trim().to_ascii_lowercase().as_str() {
                "eaid" => eaid = Some(v.trim()),
                "daid" => daid = Some(v.trim()),
                "digest" => digest = Some(v.trim()),
                _ => {}
            }
        }
    }
    let enc = match eaid {
        Some("ENC0001") | None => AutomagicEncryption::None,
        Some("ENC0002") => AutomagicEncryption::TripleDesEcb,
        Some("ENC0003") => AutomagicEncryption::Aes128Ecb,
        Some(other) => {
            return Err(SonyError::Protocol(format!(
                "unsupported automagic encryption: {other}"
            )));
        }
    };
    let alg = match daid {
        Some("HAS0001") | None => AutomagicDigest::None,
        Some("HAS0002") => AutomagicDigest::Md5,
        Some("HAS0003") => AutomagicDigest::Sha1,
        Some(other) => {
            return Err(SonyError::Protocol(format!(
                "unsupported automagic digest: {other}"
            )));
        }
    };
    Ok((enc, alg, digest, &raw[sep.0 + sep.1..]))
}

fn decrypt_ecb_nopad(cipher: Cipher, key: &[u8], ciphertext: &[u8]) -> Result<Vec<u8>, SonyError> {
    let bs = cipher.block_size();
    if ciphertext.is_empty() || !ciphertext.len().is_multiple_of(bs) {
        return Err(SonyError::Verification(format!(
            "info.xml length ({}) is not a multiple of block size ({bs})",
            ciphertext.len()
        )));
    }
    let mut crypter = Crypter::new(cipher, Mode::Decrypt, key, None)
        .map_err(|e| SonyError::Verification(format!("cipher init failed: {e}")))?;
    crypter.pad(false);
    let mut out = vec![0u8; ciphertext.len() + bs];
    let mut n = crypter
        .update(ciphertext, &mut out)
        .map_err(|e| SonyError::Verification(format!("info.xml decrypt failed: {e}")))?;
    n += crypter
        .finalize(&mut out[n..])
        .map_err(|e| SonyError::Verification(format!("info.xml decrypt finalize failed: {e}")))?;
    out.truncate(n);
    while out.last() == Some(&0) {
        out.pop();
    }
    Ok(out)
}

fn hex_lower(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len() * 2);
    for &b in bytes {
        let _ = write!(out, "{b:02x}");
    }
    out
}

/// Compute lowercase hex MD5 digest.
///
/// # Errors
///
/// Returns [`SonyError::Verification`] if OpenSSL hashing fails.
pub fn md5_hex(data: &[u8]) -> Result<String, SonyError> {
    let digest = hash(MessageDigest::md5(), data)
        .map_err(|e| SonyError::Verification(format!("md5 hash failed: {e}")))?;
    Ok(hex_lower(&digest))
}

/// Compute lowercase hex SHA-1 digest.
///
/// # Errors
///
/// Returns [`SonyError::Verification`] if OpenSSL hashing fails.
pub fn sha1_hex(data: &[u8]) -> Result<String, SonyError> {
    let digest = hash(MessageDigest::sha1(), data)
        .map_err(|e| SonyError::Verification(format!("sha1 hash failed: {e}")))?;
    Ok(hex_lower(&digest))
}

fn verify_automagic_digest(
    alg: AutomagicDigest,
    expected: Option<&str>,
    body: &[u8],
    service_id: &str,
    category_id: &str,
) -> Result<(), SonyError> {
    if alg == AutomagicDigest::None {
        return Ok(());
    }
    let expected_hex = expected
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| {
            SonyError::Verification("automagic header is missing digest field".to_owned())
        })?;
    let actual = compute_automagic_digest(alg, body, service_id, category_id)?;
    if !actual.eq_ignore_ascii_case(expected_hex) {
        return Err(SonyError::Verification(format!(
            "info.xml digest mismatch: {actual} != {expected_hex}"
        )));
    }
    Ok(())
}

/// Compute Sony Automagic chained digest (`H(H(body) + service_id + category_id)`).
///
/// # Errors
///
/// Returns [`SonyError::Verification`] if hashing fails.
pub fn compute_automagic_digest(
    alg: AutomagicDigest,
    body: &[u8],
    service_id: &str,
    category_id: &str,
) -> Result<String, SonyError> {
    match alg {
        AutomagicDigest::None => Ok(String::new()),
        AutomagicDigest::Md5 => {
            md5_hex(format!("{}{service_id}{category_id}", md5_hex(body)?).as_bytes())
        }
        AutomagicDigest::Sha1 => {
            sha1_hex(format!("{}{service_id}{category_id}", sha1_hex(body)?).as_bytes())
        }
    }
}

/// Verify downloaded firmware binary size and MD5/SHA-1 MAC checksum.
///
/// # Errors
///
/// Returns [`SonyError::Verification`] if the size or MAC does not match.
pub fn verify_downloaded_binary(
    bytes: &[u8],
    expected_size: Option<u64>,
    expected_mac: Option<&str>,
    digest_alg: AutomagicDigest,
) -> Result<(), SonyError> {
    if let Some(size) = expected_size
        && u64::try_from(bytes.len()).ok() != Some(size)
    {
        return Err(SonyError::Verification(format!(
            "firmware binary size {} != expected {size}",
            bytes.len()
        )));
    }
    if let Some(mac) = expected_mac.map(str::trim).filter(|s| !s.is_empty()) {
        let actual = match (digest_alg, mac.len()) {
            (AutomagicDigest::Md5, _) | (AutomagicDigest::None, 32) => md5_hex(bytes)?,
            (AutomagicDigest::Sha1, _) | (AutomagicDigest::None, 40) => sha1_hex(bytes)?,
            (AutomagicDigest::None, _) => {
                return Err(SonyError::Verification(format!(
                    "unsupported firmware mac length {}",
                    mac.len()
                )));
            }
        };
        if !actual.eq_ignore_ascii_case(mac) {
            return Err(SonyError::Verification(format!(
                "firmware mac mismatch: {actual} != {mac}"
            )));
        }
    }
    Ok(())
}

fn parse_and_select_automagic_xml(
    xml: &str,
    vars: &HashMap<&'static str, &str>,
    digest_alg: AutomagicDigest,
) -> Result<Option<AutomagicUpdate>, SonyError> {
    let (conditions, fallback_binary, fallback_descs) = parse_automagic_xml(xml)?;
    for cond in conditions {
        if cond.rules.iter().all(|rule| evaluate_rule(rule, vars)) {
            let Some(dist) = cond.binary.or(fallback_binary) else {
                return Ok(None);
            };
            let descriptions = if cond.descriptions.entries.is_empty() {
                fallback_descs
            } else {
                cond.descriptions
            };
            return Ok(Some(AutomagicUpdate {
                dist,
                digest_alg,
                descriptions,
            }));
        }
    }
    Ok(None)
}

fn parse_automagic_xml(
    xml: &str,
) -> Result<
    (
        Vec<ApplyConditionBlock>,
        Option<AutomagicDistribution>,
        AutomagicDescriptions,
    ),
    SonyError,
> {
    let mut reader = Reader::from_str(xml);
    let mut conditions = Vec::new();
    let mut current_cond: Option<ApplyConditionBlock> = None;
    let mut fallback_binary: Option<AutomagicDistribution> = None;
    let mut fallback_descs = AutomagicDescriptions::default();
    let mut active_desc: Option<(String, String)> = None;

    loop {
        match reader.read_event() {
            Ok(Event::Start(e)) => match e.local_name().as_ref() {
                b"ApplyCondition" => current_cond = Some(ApplyConditionBlock::default()),
                b"Descriptions" => {
                    if let Some(lang) = read_attr(&e, b"DefaultLang")? {
                        current_cond
                            .as_mut()
                            .map_or(&mut fallback_descs, |c| &mut c.descriptions)
                            .default_lang = Some(lang);
                    }
                }
                b"Description" => {
                    active_desc =
                        Some((read_attr(&e, b"Lang")?.unwrap_or_default(), String::new()));
                }
                _ => handle_leaf_tag(&e, current_cond.as_mut(), &mut fallback_binary)?,
            },
            Ok(Event::Empty(e)) => {
                handle_leaf_tag(&e, current_cond.as_mut(), &mut fallback_binary)?;
            }
            Ok(Event::Text(t)) => {
                if let Some((_, buf)) = active_desc.as_mut() {
                    buf.push_str(
                        &t.unescape()
                            .map_err(|e| SonyError::Protocol(format!("xml text error: {e}")))?,
                    );
                }
            }
            Ok(Event::CData(c)) => {
                if let Some((_, buf)) = active_desc.as_mut() {
                    buf.push_str(
                        std::str::from_utf8(&c)
                            .map_err(|e| SonyError::Protocol(format!("xml cdata error: {e}")))?,
                    );
                }
            }
            Ok(Event::End(e)) => match e.local_name().as_ref() {
                b"Description" => {
                    if let Some((lang, text)) = active_desc.take() {
                        let trimmed = text.trim();
                        if !trimmed.is_empty() {
                            current_cond
                                .as_mut()
                                .map_or(&mut fallback_descs, |c| &mut c.descriptions)
                                .entries
                                .push((lang, trimmed.to_owned()));
                        }
                    }
                }
                b"ApplyCondition" => {
                    if let Some(cond) = current_cond.take() {
                        conditions.push(cond);
                    }
                }
                _ => {}
            },
            Ok(Event::Eof) => break,
            Ok(_) => {}
            Err(e) => {
                return Err(SonyError::Protocol(format!("xml parse error: {e}")));
            }
        }
    }
    Ok((conditions, fallback_binary, fallback_descs))
}

fn handle_leaf_tag(
    elem: &BytesStart<'_>,
    current_cond: Option<&mut ApplyConditionBlock>,
    fallback_binary: &mut Option<AutomagicDistribution>,
) -> Result<(), SonyError> {
    match elem.local_name().as_ref() {
        b"Rule" => {
            if let Some(cond) = current_cond
                && let (Some(key), Some(operator)) =
                    (read_attr(elem, b"Key")?, read_attr(elem, b"Operator")?)
            {
                cond.rules.push(AutomagicRule {
                    key,
                    value: read_attr(elem, b"Value")?.unwrap_or_default(),
                    operator,
                });
            }
        }
        b"Distribution" => {
            if let Some(dist) = parse_binary_distribution(elem)? {
                let slot = current_cond.map_or(fallback_binary, |c| &mut c.binary);
                if slot.is_none() {
                    *slot = Some(dist);
                }
            }
        }
        _ => {}
    }
    Ok(())
}

fn read_attr(elem: &BytesStart<'_>, name: &[u8]) -> Result<Option<String>, SonyError> {
    for attr_res in elem.attributes() {
        let attr = attr_res.map_err(|e| SonyError::Protocol(format!("xml attr error: {e}")))?;
        if attr.key.as_ref() == name {
            return Ok(Some(
                attr.unescape_value()
                    .map_err(|e| SonyError::Protocol(format!("xml attr unescape error: {e}")))?
                    .into_owned(),
            ));
        }
    }
    Ok(None)
}

fn parse_binary_distribution(
    elem: &BytesStart<'_>,
) -> Result<Option<AutomagicDistribution>, SonyError> {
    if !read_attr(elem, b"InstallType")?
        .as_deref()
        .is_some_and(|t| t.eq_ignore_ascii_case("binary"))
    {
        return Ok(None);
    }
    let Some(version) = read_attr(elem, b"Version")?.filter(|s| !s.is_empty()) else {
        return Ok(None);
    };
    let Some(raw_uri) = read_attr(elem, b"URI")?.filter(|s| !s.is_empty()) else {
        return Ok(None);
    };
    let uri = match raw_uri.strip_prefix("http://") {
        Some(rest) => format!("https://{rest}"),
        None => raw_uri,
    };
    let mac = read_attr(elem, b"MAC")?.filter(|s| !s.is_empty());
    let size = read_attr(elem, b"Size")?.and_then(|s| s.trim().parse::<u64>().ok());
    Ok(Some(AutomagicDistribution {
        version,
        uri,
        mac,
        size,
    }))
}

fn evaluate_rule(rule: &AutomagicRule, vars: &HashMap<&'static str, &str>) -> bool {
    if rule.key == "ClientVersion" {
        return true;
    }
    let actual = vars.get(rule.key.as_str()).copied();
    match rule.operator.as_str() {
        "Exist" => return actual.is_some_and(|v| !v.is_empty()),
        "NotExist" => return actual.is_none_or(str::is_empty),
        _ => {}
    }
    let Some(actual) = actual.filter(|v| !v.is_empty()) else {
        return false;
    };
    let expected = rule.value.as_str();
    let kind = if matches!(
        rule.key.as_str(),
        "FirmwareVersion" | "FW_VERSION" | "OSVersion"
    ) {
        RuleValueKind::Version
    } else {
        RuleValueKind::Plain
    };
    match rule.operator.as_str() {
        "Equal" => {
            if kind == RuleValueKind::Version {
                compare_rule_ord(actual, expected, kind) == Ordering::Equal
            } else {
                actual == expected
            }
        }
        "NotEqual" => {
            if kind == RuleValueKind::Version {
                compare_rule_ord(actual, expected, kind) != Ordering::Equal
            } else {
                actual != expected
            }
        }
        "LessThan" => compare_rule_ord(actual, expected, kind) == Ordering::Less,
        "LessThanEqual" => compare_rule_ord(actual, expected, kind) != Ordering::Greater,
        "GreaterThan" => compare_rule_ord(actual, expected, kind) == Ordering::Greater,
        "GreaterThanEqual" => compare_rule_ord(actual, expected, kind) != Ordering::Less,
        "StartWith" => actual.starts_with(expected),
        "NotStartWith" => !actual.starts_with(expected),
        "EndWith" => actual.ends_with(expected),
        "NotEndWith" => !actual.ends_with(expected),
        "Include" => actual.contains(expected),
        "Exclude" => !actual.contains(expected),
        _ => false,
    }
}

fn compare_rule_ord(actual: &str, expected: &str, kind: RuleValueKind) -> Ordering {
    if kind == RuleValueKind::Version {
        return parse_four_part_version(actual)
            .zip(parse_four_part_version(expected))
            .map_or_else(|| compare_versions(actual, expected), |(a, b)| a.cmp(&b));
    }
    actual
        .parse::<i64>()
        .ok()
        .zip(expected.parse::<i64>().ok())
        .map_or_else(|| actual.cmp(expected), |(a, b)| a.cmp(&b))
}

fn parse_four_part_version(raw: &str) -> Option<[u32; 4]> {
    let mut parts = [0u32; 4];
    let mut count = 0usize;
    for seg in raw.trim().split('.') {
        if count >= 4 || seg.is_empty() {
            return None;
        }
        parts[count] = seg.parse::<u32>().ok()?;
        count += 1;
    }
    (count > 0).then_some(parts)
}

#[cfg(test)]
mod tests {
    use open_audioctl_transport::HttpResponse;
    use open_audioctl_transport::mock::MockHttpClient;

    use super::*;
    use crate::protocol::firmware::{SonyDeviceInfo, SonyUpdtCapability, SonyUpdtParam};

    fn sample_context() -> SonyFirmwareContext {
        SonyFirmwareContext {
            info: SonyDeviceInfo {
                model_name: "WH-1000XM6".into(),
                fw_version: "1.5.0".into(),
            },
            capability: SonyUpdtCapability {
                inquired_type: 0x04,
                resumable: true,
                tws: false,
                bg_transfer: true,
                needs_ac_check: false,
            },
            param: SonyUpdtParam {
                inquired_type: 0x04,
                category_id: "HP002".into(),
                service_id: "MDRID298400".into(),
                nation_code: "00".into(),
                language: "Russian".into(),
                serial_number: "9001234".into(),
                battery_threshold: 20,
                battery_interrupt_threshold: 10,
                unique_id: "XM6-UID".into(),
                auto_update: Some(true),
            },
            battery_percent: Some(85),
        }
    }

    fn encrypt_ecb_zero_pad(cipher: Cipher, key: &[u8], plaintext: &[u8]) -> Vec<u8> {
        let bs = cipher.block_size();
        let mut padded = plaintext.to_vec();
        if !padded.len().is_multiple_of(bs) {
            padded.resize(padded.len() + (bs - padded.len() % bs), 0u8);
        }
        let mut enc = Crypter::new(cipher, Mode::Encrypt, key, None).expect("crypter");
        enc.pad(false);
        let mut out = vec![0u8; padded.len() + bs];
        let mut n = enc.update(&padded, &mut out).expect("update");
        n += enc.finalize(&mut out[n..]).expect("finalize");
        out.truncate(n);
        out
    }

    #[test]
    fn decrypts_aes_and_3des_and_verifies_service_then_category_digest() {
        let ctx = sample_context();
        let xml = r#"<InformationFile Version="1.0"><Information><ApplyConditions><ApplyCondition>
<Rules>
  <Rule Type="System" Key="Model" Value="WH-1000XM6" Operator="Equal"/>
  <Rule Type="System" Key="FirmwareVersion" Value="2.0.0" Operator="LessThan"/>
  <Rule Type="System" Key="ClientVersion" Value="99.0.0" Operator="GreaterThanEqual"/>
</Rules>
<Distributions><Distribution InstallType="binary" Version="2.0.0" URI="http://cdn.sony.net/xm6.bin" MAC="deadbeef" Size="4096"/></Distributions>
<Descriptions DefaultLang="English">
  <Description Lang="English">English changelog</Description>
  <Description Lang="Russian">Улучшена стабильность Bluetooth</Description>
</Descriptions>
</ApplyCondition></ApplyConditions></Information></InformationFile>"#;

        let digest = compute_automagic_digest(
            AutomagicDigest::Sha1,
            xml.as_bytes(),
            &ctx.param.service_id,
            &ctx.param.category_id,
        )
        .expect("digest");
        let swapped = compute_automagic_digest(
            AutomagicDigest::Sha1,
            xml.as_bytes(),
            &ctx.param.category_id,
            &ctx.param.service_id,
        )
        .expect("swapped");
        assert_ne!(digest, swapped);

        let aes_ct =
            encrypt_ecb_zero_pad(Cipher::aes_128_ecb(), &AUTOMAGIC_AES_KEY, xml.as_bytes());
        let mut env = format!("eaid:ENC0003\ndaid:HAS0003\ndigest:{digest}\n\n").into_bytes();
        env.extend_from_slice(&aes_ct);
        let resolved = resolve_automagic_payload(&env, &ctx)
            .expect("ok")
            .expect("match");
        assert_eq!(resolved.dist.version, "2.0.0");
        assert_eq!(resolved.dist.uri, "https://cdn.sony.net/xm6.bin");
        assert_eq!(resolved.dist.size, Some(4096));
        assert_eq!(
            resolved.descriptions.select("Russian"),
            Some("Улучшена стабильность Bluetooth")
        );
        assert_eq!(
            resolved.descriptions.select("English"),
            Some("English changelog")
        );

        let md5_d = compute_automagic_digest(
            AutomagicDigest::Md5,
            xml.as_bytes(),
            &ctx.param.service_id,
            &ctx.param.category_id,
        )
        .expect("md5");
        let tdes_ct =
            encrypt_ecb_zero_pad(Cipher::des_ede3_ecb(), &AUTOMAGIC_3DES_KEY, xml.as_bytes());
        let mut env_3des = format!("eaid:ENC0002\ndaid:HAS0002\ndigest:{md5_d}\n\n").into_bytes();
        env_3des.extend_from_slice(&tdes_ct);
        assert!(
            resolve_automagic_payload(&env_3des, &ctx)
                .expect("3des ok")
                .is_some()
        );

        let mut bad = format!("eaid:ENC0003\ndaid:HAS0003\ndigest:{swapped}\n\n").into_bytes();
        bad.extend_from_slice(&aes_ct);
        assert!(matches!(
            resolve_automagic_payload(&bad, &ctx),
            Err(SonyError::Verification(_))
        ));
    }

    #[test]
    fn evaluates_all_automagic_rules_and_language_fallback() {
        let vars = HashMap::from([
            ("Model", "WH-1000XM6"),
            ("FirmwareVersion", "1.10.0"),
            ("SerialNo", "9001234"),
        ]);
        let eval = |key: &str, op: &str, val: &str| {
            evaluate_rule(
                &AutomagicRule {
                    key: key.into(),
                    value: val.into(),
                    operator: op.into(),
                },
                &vars,
            )
        };
        for (k, op, v) in [
            ("ClientVersion", "Equal", "999.0.0"),
            ("Model", "Equal", "WH-1000XM6"),
            ("Model", "NotEqual", "WH-1000XM5"),
            ("Model", "StartWith", "WH-"),
            ("Model", "NotStartWith", "WF-"),
            ("Model", "EndWith", "XM6"),
            ("Model", "NotEndWith", "XM5"),
            ("Model", "Include", "1000"),
            ("Model", "Exclude", "2000"),
            ("Model", "Exist", ""),
            ("MissingKey", "NotExist", ""),
            ("FirmwareVersion", "GreaterThan", "1.9.0"),
            ("FirmwareVersion", "GreaterThanEqual", "1.10.0"),
            ("FirmwareVersion", "LessThan", "2.0.0"),
            ("FirmwareVersion", "LessThanEqual", "1.10.0"),
            ("FirmwareVersion", "Equal", "1.10.0"),
        ] {
            assert!(eval(k, op, v), "expected {k} {op} {v}");
        }
        assert!(!eval("FirmwareVersion", "LessThan", "1.9.0"));

        let xml = r#"<InformationFile><Information><ApplyConditions><ApplyCondition>
<Rules><Rule Type="System" Key="Model" Value="WH-1000XM6" Operator="Equal"/></Rules>
<Distributions><Distribution InstallType="binary" Version="2.0.0" URI="https://cdn.sony.net/fw.bin"/></Distributions>
<Descriptions DefaultLang="Japanese"><Description Lang="Japanese">日本語</Description><Description Lang="English">English fallback</Description></Descriptions>
</ApplyCondition></ApplyConditions></Information></InformationFile>"#;
        let selected = parse_and_select_automagic_xml(xml, &vars, AutomagicDigest::None)
            .expect("ok")
            .expect("match");
        assert_eq!(
            selected.descriptions.select("Russian"),
            Some("English fallback")
        );
    }

    #[test]
    fn verifies_binary_mac_checksums() {
        let data = b"synthetic-sony-fota-image-bytes";
        let size = u64::try_from(data.len()).expect("len");
        let (sha1, md5) = (sha1_hex(data).expect("sha1"), md5_hex(data).expect("md5"));
        verify_downloaded_binary(data, Some(size), Some(&sha1), AutomagicDigest::Sha1)
            .expect("sha1");
        verify_downloaded_binary(data, Some(size), Some(&md5), AutomagicDigest::Md5).expect("md5");
        assert!(matches!(
            verify_downloaded_binary(data, Some(999), Some(&sha1), AutomagicDigest::Sha1),
            Err(SonyError::Verification(_))
        ));
        assert!(matches!(
            verify_downloaded_binary(
                data,
                Some(size),
                Some("0000000000000000000000000000000000000000"),
                AutomagicDigest::Sha1
            ),
            Err(SonyError::Verification(_))
        ));
    }

    #[tokio::test]
    async fn fetches_automagic_over_mock_http_client() {
        let ctx = sample_context();
        let xml = r#"<InformationFile Version="1.0"><Information><ApplyConditions><ApplyCondition>
<Rules><Rule Type="System" Key="Model" Value="WH-1000XM6" Operator="Equal"/></Rules>
<Distributions><Distribution InstallType="binary" Version="2.1.0" URI="https://cdn.sony.net/xm6-210.bin" Size="4096"/></Distributions>
<Descriptions DefaultLang="English"><Description Lang="English">Stability improvements</Description></Descriptions>
</ApplyCondition></ApplyConditions></Information></InformationFile>"#;
        let payload = format!("eaid:ENC0001\ndaid:HAS0001\n\n{xml}").into_bytes();

        let mut http = MockHttpClient::default();
        http.register(
            automagic_info_url(&ctx),
            HttpResponse {
                status: 200,
                headers: Vec::new(),
                body: payload,
            },
        );

        let update = fetch_automagic_update(&http, &ctx, None)
            .await
            .expect("fetch ok")
            .expect("update found");
        assert_eq!(update.dist.version, "2.1.0");
        assert_eq!(
            update.descriptions.select("English"),
            Some("Stability improvements")
        );
    }
}
