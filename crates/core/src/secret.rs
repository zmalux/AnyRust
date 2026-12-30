//! Proteção dos segredos gravados no disco.
//!
//! No Windows, a DPAPI cifra com a conta do usuário: o arquivo copiado para outro
//! computador, ou lido por outra conta, não serve para nada. No Linux e no Android
//! vale a permissão do arquivo, legível só pelo dono.

use std::io::Result;

const MARK: &[u8] = b"DPAPI1\0";

pub fn seal(plain: &[u8]) -> Result<Vec<u8>> {
    #[cfg(windows)]
    return Ok([MARK, &dpapi::run(plain, true)?].concat());
    #[cfg(not(windows))]
    Ok(plain.to_vec())
}

/// Aceita também o que versões antigas gravaram sem cifrar.
pub fn open(stored: &[u8]) -> Result<Vec<u8>> {
    match stored.strip_prefix(MARK) {
        None => Ok(stored.to_vec()),
        #[cfg(windows)]
        Some(c) => dpapi::run(c, false),
        #[cfg(not(windows))]
        Some(_) => Err(std::io::Error::other("cifrado em um Windows")),
    }
}

pub fn is_sealed(stored: &[u8]) -> bool {
    !cfg!(windows) || stored.starts_with(MARK)
}

#[cfg(windows)]
mod dpapi {
    use std::{
        io::{Error, Result},
        ptr,
    };

    use windows_sys::Win32::{
        Foundation::LocalFree,
        Security::Cryptography::{
            CRYPT_INTEGER_BLOB, CRYPTPROTECT_UI_FORBIDDEN, CryptProtectData, CryptUnprotectData,
        },
    };

    pub fn run(data: &[u8], seal: bool) -> Result<Vec<u8>> {
        let input = CRYPT_INTEGER_BLOB {
            cbData: u32::try_from(data.len()).map_err(Error::other)?,
            pbData: data.as_ptr().cast_mut(),
        };
        let mut out = CRYPT_INTEGER_BLOB {
            cbData: 0,
            pbData: ptr::null_mut(),
        };
        // SAFETY: a entrada não é alterada, e a saída é alocada pelo sistema e
        // liberada aqui, depois de copiada.
        unsafe {
            let ok = if seal {
                CryptProtectData(
                    &input,
                    ptr::null(),
                    ptr::null(),
                    ptr::null(),
                    ptr::null(),
                    CRYPTPROTECT_UI_FORBIDDEN,
                    &mut out,
                )
            } else {
                CryptUnprotectData(
                    &input,
                    ptr::null_mut(),
                    ptr::null(),
                    ptr::null(),
                    ptr::null(),
                    CRYPTPROTECT_UI_FORBIDDEN,
                    &mut out,
                )
            };
            if ok == 0 {
                return Err(Error::last_os_error());
            }
            let v = std::slice::from_raw_parts(out.pbData, out.cbData as usize).to_vec();
            ptr::write_bytes(out.pbData, 0, out.cbData as usize);
            LocalFree(out.pbData.cast());
            Ok(v)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn secrets_come_back_and_old_files_still_open() {
        let s = seal(b"segredo").unwrap();
        assert!(is_sealed(&s));
        assert_eq!(open(&s).unwrap(), b"segredo");
        assert_eq!(open(b"antigo").unwrap(), b"antigo");
        if cfg!(windows) {
            assert!(!s.windows(7).any(|w| w == b"segredo"));
        }
    }
}
