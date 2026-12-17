//! Share codes: a profile's mod list (exact versions) packed into one line of text.

use std::io::{Read, Write};

use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use flate2::{Compression, read::DeflateDecoder, write::DeflateEncoder};
use serde::{Deserialize, Serialize};

const PREFIX: &str = "MODLIST1:";

#[derive(Serialize, Deserialize)]
pub struct SharedProfile {
    pub name: String,
    /// "Owner-Name-Version" for each mod.
    pub mods: Vec<String>,
}

pub fn encode(profile: &SharedProfile) -> String {
    let json = serde_json::to_vec(profile).expect("plain struct always serializes");
    let mut encoder = DeflateEncoder::new(Vec::new(), Compression::best());
    encoder
        .write_all(&json)
        .expect("writing to memory can't fail");
    let packed = encoder.finish().expect("writing to memory can't fail");
    format!("{PREFIX}{}", URL_SAFE_NO_PAD.encode(packed))
}

pub fn decode(code: &str) -> Result<SharedProfile, String> {
    const NOT_A_CODE: &str = "That doesn't look like a share code.";
    let body = code.trim().strip_prefix(PREFIX).ok_or(NOT_A_CODE)?;
    let packed = URL_SAFE_NO_PAD
        .decode(body.trim())
        .map_err(|_| NOT_A_CODE)?;
    let mut json = Vec::new();
    // Cap the unpacked size so a malicious code can't eat all the memory.
    DeflateDecoder::new(packed.as_slice())
        .take(1 << 20)
        .read_to_end(&mut json)
        .map_err(|_| NOT_A_CODE)?;
    let profile: SharedProfile = serde_json::from_slice(&json).map_err(|_| NOT_A_CODE)?;
    let valid = |r: &String| {
        r.len() < 200
            && r.chars()
                .all(|c| c.is_ascii_alphanumeric() || "-_.".contains(c))
    };
    if profile.mods.is_empty() || profile.mods.len() > 500 || !profile.mods.iter().all(valid) {
        return Err(NOT_A_CODE.to_owned());
    }
    Ok(profile)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trips() {
        let profile = SharedProfile {
            name: "Boss rush".to_owned(),
            mods: vec![
                "silksong_modding-BepInExPack_Silksong-1.0.3".to_owned(),
                "momochi003-Pantheon_Of_Pharloom-1.3.2".to_owned(),
            ],
        };
        let code = encode(&profile);
        assert!(code.starts_with(PREFIX));
        let back = decode(&format!("  {code}\n")).unwrap();
        assert_eq!(back.name, "Boss rush");
        assert_eq!(back.mods, profile.mods);
        assert!(decode("hello").is_err());
        assert!(decode("MODLIST1:!!!").is_err());
    }
}
