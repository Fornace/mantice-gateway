use std::fs;
use std::io::Read;

pub fn secret() -> Result<String, String> {
    let mut bytes = [0_u8; 24];
    fs::File::open("/dev/urandom")
        .and_then(|mut file| file.read_exact(&mut bytes))
        .map_err(|error| format!("secure randomness unavailable: {error}"))?;
    Ok(super::hex_encode(&bytes))
}
