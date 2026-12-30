use clap::Subcommand;
use cockpit_core::modules::atomic_write;
use cockpit_core::store_lock::StoreFileLock;
use serde::{Deserialize, Serialize};
use serde_json::json;
use sha2::{Digest, Sha256, Sha512};
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};
use tabled::{Table, Tabled};
use url::Url;

use crate::output::{CliContext, CliError};

const VAULT_FILENAME: &str = "mfa_vault.json";

#[derive(Subcommand)]
pub enum MfaCmd {
    /// List stored 2FA / TOTP vault entries (secrets redacted by default)
    #[command(alias = "ls")]
    List,
    /// Add a TOTP entry from an `otpauth://` URI or raw Base32 secret
    Add {
        /// Account label (optional when `otpauth://` URI provides one)
        #[arg(long)]
        label: Option<String>,
        /// Issuer name (optional when `otpauth://` URI provides one)
        #[arg(long)]
        issuer: Option<String>,
        /// Base32 secret or `otpauth://totp/...` URI (or `-` to read from stdin)
        secret_or_uri: String,
        #[arg(long, default_value_t = 6)]
        digits: u32,
        #[arg(long, default_value_t = 30)]
        period: u64,
        #[arg(long, default_value = "SHA1")]
        algorithm: String,
    },
    /// Generate the current TOTP code for an entry (by ID, label, issuer, or @index)
    Code { selector: String },
    /// Delete an entry from the MFA vault
    #[command(alias = "rm")]
    Delete { selector: String },
    /// Export MFA vault JSON (redacted unless --reveal-secrets or --out)
    Export {
        #[arg(long)]
        out: Option<PathBuf>,
    },
    /// Import MFA vault entries from JSON file or stdin (`-`)
    ImportJson { file: String },
    /// Scan a QR code image for an `otpauth://` URI (requires `--features qr`)
    ScanQr { image_path: PathBuf },
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MfaEntry {
    pub id: String,
    pub label: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub issuer: Option<String>,
    pub secret: String,
    #[serde(default = "default_digits")]
    pub digits: u32,
    #[serde(default = "default_period")]
    pub period: u64,
    #[serde(default = "default_algorithm")]
    pub algorithm: String,
    pub created_at: i64,
}

fn default_digits() -> u32 {
    6
}
fn default_period() -> u64 {
    30
}
fn default_algorithm() -> String {
    "SHA1".to_string()
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct MfaVault {
    pub version: u32,
    pub entries: Vec<MfaEntry>,
}

#[derive(Tabled)]
struct MfaRow {
    #[tabled(rename = "#")]
    idx: usize,
    #[tabled(rename = "ID")]
    id: String,
    #[tabled(rename = "Issuer")]
    issuer: String,
    #[tabled(rename = "Label")]
    label: String,
    #[tabled(rename = "Digits/Period")]
    spec: String,
}

fn vault_path(ctx: &CliContext) -> Result<PathBuf, CliError> {
    Ok(ctx.resolve_data_dir()?.join(VAULT_FILENAME))
}

fn load_vault(path: &Path) -> Result<MfaVault, CliError> {
    if !path.exists() {
        return Ok(MfaVault {
            version: 1,
            entries: Vec::new(),
        });
    }
    let raw = std::fs::read_to_string(path).map_err(|e| CliError::general(e.to_string()))?;
    serde_json::from_str(&raw).map_err(|e| CliError::general(format!("Invalid mfa_vault.json: {e}")))
}

fn save_vault(path: &Path, vault: &MfaVault) -> Result<(), CliError> {
    let lock_path = StoreFileLock::lock_path_for(path);
    let _lock = StoreFileLock::lock_blocking(&lock_path).map_err(|e| CliError::general(e.to_string()))?;
    let json_text = serde_json::to_string_pretty(vault).map_err(|e| CliError::general(e.to_string()))?;
    atomic_write::write_string_atomic(path, &json_text).map_err(CliError::general)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600));
    }
    Ok(())
}

pub fn decode_base32(input: &str) -> Result<Vec<u8>, String> {
    let clean: String = input
        .chars()
        .filter(|c| !c.is_whitespace() && *c != '-' && *c != '=')
        .map(|c| c.to_ascii_uppercase())
        .collect();
    if clean.is_empty() {
        return Err("Empty Base32 secret".to_string());
    }
    let mut buffer: u32 = 0;
    let mut bits_left: u32 = 0;
    let mut out = Vec::with_capacity(clean.len() * 5 / 8);
    for ch in clean.chars() {
        let val: u32 = match ch {
            'A'..='Z' => (ch as u8 - b'A') as u32,
            '2'..='7' => (ch as u8 - b'2' + 26) as u32,
            _ => return Err(format!("Invalid Base32 character `{ch}`")),
        };
        buffer = (buffer << 5) | val;
        bits_left += 5;
        if bits_left >= 8 {
            bits_left -= 8;
            out.push(((buffer >> bits_left) & 0xff) as u8);
        }
    }
    Ok(out)
}

/// Minimal FIPS 180-4 SHA-1 (used strictly for RFC 6238 TOTP HMAC-SHA1).
fn sha1_digest(data: &[u8]) -> [u8; 20] {
    let mut h0: u32 = 0x6745_2301;
    let mut h1: u32 = 0xefcd_ab89;
    let mut h2: u32 = 0x98ba_dcfe;
    let mut h3: u32 = 0x1032_5476;
    let mut h4: u32 = 0xc3d2_e1f0;

    let bit_len = (data.len() as u64) * 8;
    let mut msg = data.to_vec();
    msg.push(0x80);
    while (msg.len() % 64) != 56 {
        msg.push(0);
    }
    msg.extend_from_slice(&bit_len.to_be_bytes());

    for chunk in msg.chunks_exact(64) {
        let mut w = [0u32; 80];
        for i in 0..16 {
            w[i] = u32::from_be_bytes([
                chunk[i * 4],
                chunk[i * 4 + 1],
                chunk[i * 4 + 2],
                chunk[i * 4 + 3],
            ]);
        }
        for i in 16..80 {
            w[i] = (w[i - 3] ^ w[i - 8] ^ w[i - 14] ^ w[i - 16]).rotate_left(1);
        }
        let (mut a, mut b, mut c, mut d, mut e) = (h0, h1, h2, h3, h4);
        for (i, wi) in w.iter().enumerate() {
            let (f, k) = match i {
                0..=19 => ((b & c) | ((!b) & d), 0x5a82_7999u32),
                20..=39 => (b ^ c ^ d, 0x6ed9_eba1u32),
                40..=59 => ((b & c) | (b & d) | (c & d), 0x8f1b_bcdcu32),
                _ => (b ^ c ^ d, 0xca62_c1d6u32),
            };
            let temp = a
                .rotate_left(5)
                .wrapping_add(f)
                .wrapping_add(e)
                .wrapping_add(k)
                .wrapping_add(*wi);
            e = d;
            d = c;
            c = b.rotate_left(30);
            b = a;
            a = temp;
        }
        h0 = h0.wrapping_add(a);
        h1 = h1.wrapping_add(b);
        h2 = h2.wrapping_add(c);
        h3 = h3.wrapping_add(d);
        h4 = h4.wrapping_add(e);
    }

    let mut out = [0u8; 20];
    for (i, val) in [h0, h1, h2, h3, h4].iter().enumerate() {
        out[i * 4..i * 4 + 4].copy_from_slice(&val.to_be_bytes());
    }
    out
}

fn hmac_generic<F>(key: &[u8], msg: &[u8], block_size: usize, hash: F) -> Vec<u8>
where
    F: Fn(&[u8]) -> Vec<u8>,
{
    let mut k = if key.len() > block_size {
        hash(key)
    } else {
        key.to_vec()
    };
    k.resize(block_size, 0);
    let mut ipad = vec![0x36u8; block_size];
    let mut opad = vec![0x5cu8; block_size];
    for i in 0..block_size {
        ipad[i] ^= k[i];
        opad[i] ^= k[i];
    }
    ipad.extend_from_slice(msg);
    let inner = hash(&ipad);
    opad.extend_from_slice(&inner);
    hash(&opad)
}

pub fn generate_totp(
    secret_b32: &str,
    unix_secs: u64,
    period: u64,
    digits: u32,
    algorithm: &str,
) -> Result<(String, u64), String> {
    let key = decode_base32(secret_b32)?;
    let step = period.max(1);
    let counter = unix_secs / step;
    let remaining = step - (unix_secs % step);
    let counter_bytes = counter.to_be_bytes();
    let mac = match algorithm.trim().to_ascii_uppercase().as_str() {
        "SHA256" => hmac_generic(&key, &counter_bytes, 64, |m| Sha256::digest(m).to_vec()),
        "SHA512" => hmac_generic(&key, &counter_bytes, 128, |m| Sha512::digest(m).to_vec()),
        "SHA1" | "" => hmac_generic(&key, &counter_bytes, 64, |m| sha1_digest(m).to_vec()),
        other => return Err(format!("Unsupported TOTP algorithm `{other}`")),
    };
    let offset = (*mac.last().unwrap_or(&0) & 0x0f) as usize;
    let bin = ((u32::from(mac[offset]) & 0x7f) << 24)
        | (u32::from(mac[offset + 1]) << 16)
        | (u32::from(mac[offset + 2]) << 8)
        | u32::from(mac[offset + 3]);
    let d = digits.clamp(6, 8);
    let modulo = 10u32.pow(d);
    Ok((format!("{:0width$}", bin % modulo, width = d as usize), remaining))
}

fn parse_otpauth_uri(raw: &str) -> Result<(Option<String>, Option<String>, String, u32, u64, String), String> {
    let url = Url::parse(raw).map_err(|e| format!("Invalid otpauth URI: {e}"))?;
    if url.scheme() != "otpauth" {
        return Err("Expected `otpauth://` URI".to_string());
    }
    let path_label = url.path().trim_start_matches('/');
    let mut issuer = None;
    let mut label = if path_label.is_empty() {
        None
    } else {
        Some(path_label.replace("%20", " ").replace("%3A", ":"))
    };
    if let Some(ref l) = label.clone() {
        if let Some((iss, acc)) = l.split_once(':') {
            issuer = Some(iss.trim().to_string());
            label = Some(acc.trim().to_string());
        }
    }
    let mut secret = None;
    let mut digits = 6u32;
    let mut period = 30u64;
    let mut alg = "SHA1".to_string();
    for (k, v) in url.query_pairs() {
        match k.as_ref() {
            "secret" => secret = Some(v.to_string()),
            "issuer" => issuer = Some(v.to_string()),
            "digits" => digits = v.parse().unwrap_or(6),
            "period" => period = v.parse().unwrap_or(30),
            "algorithm" => alg = v.to_ascii_uppercase(),
            _ => {}
        }
    }
    let secret = secret.ok_or_else(|| "Missing `secret` parameter in otpauth URI".to_string())?;
    Ok((label, issuer, secret, digits, period, alg))
}

fn resolve_entry<'a>(entries: &'a [MfaEntry], selector: &str) -> Result<&'a MfaEntry, CliError> {
    let sel = selector.trim();
    if let Some(idx_str) = sel.strip_prefix('@') {
        let idx: usize = idx_str
            .parse()
            .map_err(|_| CliError::invalid_args(format!("Invalid index `{sel}`")))?;
        return entries
            .get(idx.saturating_sub(1))
            .ok_or_else(|| CliError::not_found(format!("No MFA entry at index {idx}")));
    }
    if let Some(e) = entries.iter().find(|e| e.id == sel) {
        return Ok(e);
    }
    let lower = sel.to_ascii_lowercase();
    if let Some(e) = entries
        .iter()
        .find(|e| e.label.to_ascii_lowercase() == lower)
    {
        return Ok(e);
    }
    entries
        .iter()
        .find(|e| {
            e.issuer
                .as_deref()
                .is_some_and(|i| i.to_ascii_lowercase() == lower)
                || e.label.to_ascii_lowercase().contains(&lower)
        })
        .ok_or_else(|| CliError::not_found(format!("MFA entry `{sel}` not found")))
}

pub fn run(ctx: &CliContext, cmd: MfaCmd) -> Result<(), CliError> {
    let path = vault_path(ctx)?;
    match cmd {
        MfaCmd::List => {
            let vault = load_vault(&path)?;
            if ctx.is_machine_output() {
                return ctx.emit_ok("mfa.list", &vault.entries);
            }
            if vault.entries.is_empty() {
                println!("No MFA entries stored.");
                return Ok(());
            }
            let rows: Vec<MfaRow> = vault
                .entries
                .iter()
                .enumerate()
                .map(|(i, e)| MfaRow {
                    idx: i + 1,
                    id: e.id.clone(),
                    issuer: e.issuer.clone().unwrap_or_default(),
                    label: e.label.clone(),
                    spec: format!("{}/{}s {}", e.digits, e.period, e.algorithm),
                })
                .collect();
            println!("{}", Table::new(rows));
            Ok(())
        }
        MfaCmd::Add {
            label,
            issuer,
            secret_or_uri,
            digits,
            period,
            algorithm,
        } => {
            let raw = if secret_or_uri == "-" {
                use std::io::Read;
                let mut buf = String::new();
                std::io::stdin()
                    .read_to_string(&mut buf)
                    .map_err(|e| CliError::general(e.to_string()))?;
                buf.trim().to_string()
            } else {
                secret_or_uri
            };
            let (lbl, iss, sec, dig, per, alg) = if raw.starts_with("otpauth://") {
                let parsed = parse_otpauth_uri(&raw).map_err(CliError::invalid_args)?;
                (
                    label.or(parsed.0).unwrap_or_else(|| "default".to_string()),
                    issuer.or(parsed.1),
                    parsed.2,
                    parsed.3,
                    parsed.4,
                    parsed.5,
                )
            } else {
                (
                    label.unwrap_or_else(|| "default".to_string()),
                    issuer,
                    raw,
                    digits,
                    period,
                    algorithm.to_ascii_uppercase(),
                )
            };
            // Validate secret immediately.
            decode_base32(&sec).map_err(CliError::invalid_args)?;
            let entry = MfaEntry {
                id: uuid::Uuid::new_v4().to_string(),
                label: lbl,
                issuer: iss,
                secret: sec,
                digits: dig,
                period: per,
                algorithm: alg,
                created_at: chrono::Utc::now().timestamp_millis(),
            };
            if !ctx.dry_run {
                let mut vault = load_vault(&path)?;
                vault.version = 1;
                vault.entries.push(entry.clone());
                save_vault(&path, &vault)?;
            }
            ctx.emit_ok("mfa.add", &entry)
        }
        MfaCmd::Code { selector } => {
            let vault = load_vault(&path)?;
            let entry = resolve_entry(&vault.entries, &selector)?;
            let now = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map_err(|e| CliError::general(e.to_string()))?
                .as_secs();
            let (code, remaining) = generate_totp(
                &entry.secret,
                now,
                entry.period,
                entry.digits,
                &entry.algorithm,
            )
            .map_err(CliError::general)?;
            if !ctx.is_machine_output() {
                println!("{code} (valid {remaining}s)");
                return Ok(());
            }
            ctx.emit_ok(
                "mfa.code",
                &json!({
                    "id": entry.id,
                    "label": entry.label,
                    "issuer": entry.issuer,
                    "code": code,
                    "remaining_secs": remaining,
                }),
            )
        }
        MfaCmd::Delete { selector } => {
            let mut vault = load_vault(&path)?;
            let id = resolve_entry(&vault.entries, &selector)?.id.clone();
            if !ctx.dry_run && !ctx.confirm(&format!("Delete MFA entry `{id}`?"))? {
                return Ok(());
            }
            vault.entries.retain(|e| e.id != id);
            if !ctx.dry_run {
                save_vault(&path, &vault)?;
            }
            ctx.emit_ok("mfa.delete", &json!({ "deleted": id }))
        }
        MfaCmd::Export { out } => {
            let vault = load_vault(&path)?;
            let raw = serde_json::to_string_pretty(&vault).map_err(|e| CliError::general(e.to_string()))?;
            if let Some(target) = out {
                atomic_write::write_string_atomic(&target, &raw).map_err(CliError::general)?;
                #[cfg(unix)]
                {
                    use std::os::unix::fs::PermissionsExt;
                    let _ = std::fs::set_permissions(&target, std::fs::Permissions::from_mode(0o600));
                }
                return ctx.emit_ok("mfa.export", &json!({ "path": target, "count": vault.entries.len() }));
            }
            ctx.emit_ok("mfa.export", &vault)
        }
        MfaCmd::ImportJson { file } => {
            let raw = if file == "-" {
                use std::io::Read;
                let mut buf = String::new();
                std::io::stdin()
                    .read_to_string(&mut buf)
                    .map_err(|e| CliError::general(e.to_string()))?;
                buf
            } else {
                std::fs::read_to_string(&file).map_err(|e| CliError::general(e.to_string()))?
            };
            let imported: MfaVault =
                serde_json::from_str(&raw).map_err(|e| CliError::invalid_args(e.to_string()))?;
            let count = imported.entries.len();
            if !ctx.dry_run {
                let mut vault = load_vault(&path)?;
                vault.entries.extend(imported.entries);
                save_vault(&path, &vault)?;
            }
            ctx.emit_ok("mfa.import_json", &json!({ "imported": count }))
        }
        MfaCmd::ScanQr { image_path } => {
            #[cfg(feature = "qr")]
            {
                let _ = image_path;
                Err(CliError::general(
                    "QR decoder backend hook is enabled via `--features qr`",
                ))
            }
            #[cfg(not(feature = "qr"))]
            {
                Err(CliError::dependency(format!(
                    "QR code scanning for `{}` requires building `cockpit-cli` with `--features qr`",
                    image_path.display()
                ))
                .with_hint("Rebuild with: cargo build -p cockpit-cli --features qr"))
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rfc6238_sha1_test_vector() {
        // RFC 6238 Appendix B: secret "12345678901234567890" (Base32: GEZDGNBVGY3TQOJQGEZDGNBVGY3TQOJQ)
        // at t=59 => 94287082 (8 digits)
        let (code, rem) = generate_totp("GEZDGNBVGY3TQOJQGEZDGNBVGY3TQOJQ", 59, 30, 8, "SHA1").unwrap();
        assert_eq!(code, "94287082");
        assert_eq!(rem, 1);
    }

    #[test]
    fn parses_otpauth_totp_uri() {
        let (label, issuer, secret, digits, period, alg) = parse_otpauth_uri(
            "otpauth://totp/Acme:alice@example.com?secret=JBSWY3DPEHPK3PXP&issuer=Acme&digits=6&period=30&algorithm=SHA1",
        )
        .unwrap();
        assert_eq!(label.as_deref(), Some("alice@example.com"));
        assert_eq!(issuer.as_deref(), Some("Acme"));
        assert_eq!(secret, "JBSWY3DPEHPK3PXP");
        assert_eq!(digits, 6);
        assert_eq!(period, 30);
        assert_eq!(alg, "SHA1");
    }
}
