//! The installer package that `scripts/build-setup.ps1` appends to the setup program:
//! `<setup.exe><Kestrel.msi><JSON><JSON length: u32><MSI length: u64><MAGIC>`, little endian.

use std::fs::File;
use std::io::{self, Read, Seek, SeekFrom, Write};
use std::path::PathBuf;

use serde::Deserialize;

const MAGIC: &[u8; 16] = b"KESTREL-SETUP-01";
const FOOTER: u64 = 4 + 8 + 16;

/// Facts about the appended MSI.
#[derive(Clone, Debug, Default, Deserialize, PartialEq)]
pub struct Info {
    pub version: String,
    pub product_code: String,
    /// Size of the installed files in bytes.
    pub installed_size: u64,
}

#[derive(Clone, Debug)]
pub struct Package {
    pub info: Info,
    source: PathBuf,
    offset: u64,
    length: u64,
}

impl Package {
    /// Finds the package at the end of `source`. A download that was cut short has none.
    pub fn open(source: PathBuf) -> io::Result<Self> {
        let damaged = || io::Error::new(io::ErrorKind::InvalidData, "no installer package");
        let mut file = File::open(&source)?;
        let size = file.metadata()?.len();
        let footer_at = size.checked_sub(FOOTER).ok_or_else(damaged)?;
        file.seek(SeekFrom::Start(footer_at))?;
        let mut footer = [0; FOOTER as usize];
        file.read_exact(&mut footer)?;
        let (json_length, rest) = footer.split_at(4);
        let (length, magic) = rest.split_at(8);
        if magic != MAGIC {
            return Err(damaged());
        }
        let json_length = u64::from(u32::from_le_bytes(json_length.try_into().unwrap()));
        let length = u64::from_le_bytes(length.try_into().unwrap());
        let json_at = footer_at.checked_sub(json_length).ok_or_else(damaged)?;
        let offset = json_at.checked_sub(length).ok_or_else(damaged)?;
        file.seek(SeekFrom::Start(json_at))?;
        let mut json = Vec::new();
        file.take(json_length).read_to_end(&mut json)?;
        let info = serde_json::from_slice(&json).map_err(|_| damaged())?;
        Ok(Self {
            info,
            source,
            offset,
            length,
        })
    }

    /// Copies the MSI to `target`.
    #[cfg_attr(not(windows), allow(dead_code))]
    pub fn write_msi(&self, target: &mut impl Write) -> io::Result<()> {
        let mut file = File::open(&self.source)?;
        file.seek(SeekFrom::Start(self.offset))?;
        let copied = io::copy(&mut file.take(self.length), target)?;
        if copied == self.length {
            Ok(())
        } else {
            Err(io::ErrorKind::UnexpectedEof.into())
        }
    }

    /// Stands in for the real package where there is no Windows Installer.
    #[cfg(not(windows))]
    pub fn sample() -> Self {
        Self {
            info: Info {
                version: env!("CARGO_PKG_VERSION").into(),
                product_code: String::new(),
                installed_size: 510_000_000,
            },
            source: PathBuf::new(),
            offset: 0,
            length: 0,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn write(name: &str, bytes: &[u8]) -> PathBuf {
        let path = std::env::temp_dir().join(format!("{name}-{}", std::process::id()));
        std::fs::write(&path, bytes).unwrap();
        path
    }

    fn packed() -> Vec<u8> {
        let json = br#"{"version":"4.3.0","product_code":"{A}","installed_size":7}"#;
        let mut bytes = b"program".to_vec();
        bytes.extend(b"the msi");
        bytes.extend(json);
        bytes.extend((json.len() as u32).to_le_bytes());
        bytes.extend(7u64.to_le_bytes());
        bytes.extend(MAGIC);
        bytes
    }

    #[test]
    fn reads_the_package_behind_the_program() {
        let path = write("kestrel-setup-good", &packed());
        let package = Package::open(path.clone()).unwrap();
        assert_eq!(package.info.version, "4.3.0");
        assert_eq!(package.info.product_code, "{A}");
        let mut msi = Vec::new();
        package.write_msi(&mut msi).unwrap();
        assert_eq!(msi, b"the msi");
        std::fs::remove_file(path).unwrap();
    }

    #[test]
    fn a_cut_download_is_refused() {
        let bytes = packed();
        for length in [0, 5, bytes.len() - 1] {
            let path = write(&format!("kestrel-setup-cut{length}"), &bytes[..length]);
            assert!(Package::open(path.clone()).is_err(), "{length}");
            std::fs::remove_file(path).unwrap();
        }
    }
}
