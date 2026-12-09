//! Authenticode signer check (`WinVerifyTrust`) used before running `nvidia-smi`.
//!
//! S3 showed that the `nvidia-smi.exe` the driver puts in System32 has no embedded signature:
//! it is signed through the driver's **catalog**, by "Microsoft Windows Hardware Compatibility
//! Publisher". So the check is: embedded signature first; if the file has none, find the
//! system catalog that lists the file's hash and verify the file as a member of that catalog.
//! Either way `WinVerifyTrust` (policy `WINTRUST_ACTION_GENERIC_VERIFY_V2`) checks the chain
//! to a trusted root and accepts an expired signing certificate when the signature is
//! timestamped. Which signer is acceptable is decided by `parse::nvidia_smi_signer_allowed`.
//!
//! Revocation: checked for the whole chain except the root (`WTD_REVOKE_WHOLECHAIN` +
//! `WTD_REVOCATION_CHECK_CHAIN_EXCLUDE_ROOT`), with cache-only URL retrieval, so the check
//! never waits for the network. A revocation status that is not in the cache is "offline",
//! which the default Authenticode policy accepts; a cached revocation is refused. The file
//! lives in System32, which only administrators and TrustedInstaller can change.
//!
//! The catalog functions (`CryptCATAdmin*`) and the two `WTHelper*` functions are declared
//! here by hand: in the `windows` crate they need the `Win32_Security_Cryptography_Catalog`
//! and `Win32_Security_Cryptography_Sip` features, which the workspace does not enable.

use std::ffi::c_void;
use std::fs::File;
use std::os::windows::ffi::OsStrExt;
use std::os::windows::io::AsRawHandle;
use std::path::Path;
use std::ptr;

use windows::Win32::Foundation::{HANDLE, HWND};
use windows::Win32::Security::Cryptography::CertGetNameStringW;
use windows::Win32::Security::WinTrust::{
    CRYPT_PROVIDER_SGNR, WINTRUST_ACTION_GENERIC_VERIFY_V2, WINTRUST_CATALOG_INFO, WINTRUST_DATA,
    WINTRUST_DATA_0, WINTRUST_DATA_UNION_CHOICE, WINTRUST_FILE_INFO, WTD_CACHE_ONLY_URL_RETRIEVAL,
    WTD_CHOICE_CATALOG, WTD_CHOICE_FILE, WTD_REVOCATION_CHECK_CHAIN_EXCLUDE_ROOT,
    WTD_REVOKE_WHOLECHAIN, WTD_STATEACTION_CLOSE, WTD_STATEACTION_VERIFY, WTD_UI_NONE,
    WinVerifyTrust,
};
use windows::core::PCWSTR;

use super::parse::Signer;

/// `TRUST_E_NOSIGNATURE`: the file has no embedded signature.
const TRUST_E_NOSIGNATURE: i32 = 0x800B_0100_u32 as i32;
/// `TRUST_E_SUBJECT_FORM_UNKNOWN`: not a file type that can carry an embedded signature.
const TRUST_E_SUBJECT_FORM_UNKNOWN: i32 = 0x800B_0003_u32 as i32;
/// `TRUST_E_PROVIDER_UNKNOWN`: no signature provider for this file type.
const TRUST_E_PROVIDER_UNKNOWN: i32 = 0x800B_0001_u32 as i32;
/// `CERT_NAME_ATTR_TYPE` / `CERT_NAME_SIMPLE_DISPLAY_TYPE` (wincrypt.h).
const CERT_NAME_ATTR_TYPE: u32 = 3;
const CERT_NAME_SIMPLE_DISPLAY_TYPE: u32 = 4;
/// `szOID_ORGANIZATION_NAME` ("O"), NUL-terminated ANSI.
const OID_ORGANIZATION_NAME: &[u8] = b"2.5.4.10\0";
/// `MAX_PATH`, the size of `CATALOG_INFO::wszCatalogFile`.
const MAX_PATH: usize = 260;

/// Why a file was not accepted.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TrustError {
    /// The file could not be opened or hashed.
    Io(String),
    /// Neither an embedded signature nor a system catalog covers the file.
    NotSigned,
    /// `WinVerifyTrust` rejected the signature (HRESULT-style code).
    Untrusted(i32),
    /// The signature verified but its signer could not be read.
    NoSignerInfo,
}

/// Verifies the signature of `path` (embedded, else catalog) and returns its signer.
pub fn verify_file(path: &Path) -> Result<Signer, TrustError> {
    match verify_embedded(path) {
        Ok(signer) => Ok(signer),
        Err(TrustError::Untrusted(code))
            if code == TRUST_E_NOSIGNATURE
                || code == TRUST_E_SUBJECT_FORM_UNKNOWN
                || code == TRUST_E_PROVIDER_UNKNOWN =>
        {
            verify_catalog(path)
        }
        Err(other) => Err(other),
    }
}

fn wide(path: &Path) -> Vec<u16> {
    path.as_os_str().encode_wide().chain(Some(0)).collect()
}

fn open(path: &Path) -> Result<File, TrustError> {
    File::open(path).map_err(|error| TrustError::Io(error.to_string()))
}

fn verify_embedded(path: &Path) -> Result<Signer, TrustError> {
    let file = open(path)?;
    let path_wide = wide(path);
    let mut info = WINTRUST_FILE_INFO {
        cbStruct: size_of::<WINTRUST_FILE_INFO>() as u32,
        pcwszFilePath: PCWSTR(path_wide.as_ptr()),
        hFile: HANDLE(file.as_raw_handle()),
        pgKnownSubject: ptr::null_mut(),
    };
    let subject = WINTRUST_DATA_0 {
        pFile: &raw mut info,
    };
    let (common_name, organization) = win_verify_trust(WTD_CHOICE_FILE, subject)?;
    Ok(Signer {
        common_name,
        organization,
        catalog: false,
    })
}

/// `CATALOG_INFO` (mscat.h).
#[repr(C)]
struct CatalogInfo {
    cb_struct: u32,
    wsz_catalog_file: [u16; MAX_PATH],
}

// The catalog API of wintrust.dll (mscat.h) and two provider-data helpers (wintrust.h).
// Handles (HCATADMIN, HCATINFO) are pointer-sized. `CRYPT_PROVIDER_DATA` is only passed
// through, so it is an opaque pointer here.
#[allow(non_snake_case)]
#[link(name = "wintrust.dll", kind = "raw-dylib", modifiers = "+verbatim")]
unsafe extern "system" {
    fn CryptCATAdminAcquireContext2(
        ph_cat_admin: *mut isize,
        pg_subsystem: *const c_void,
        pwsz_hash_algorithm: *const u16,
        p_strong_hash_policy: *const c_void,
        dw_flags: u32,
    ) -> i32;
    fn CryptCATAdminCalcHashFromFileHandle2(
        h_cat_admin: isize,
        h_file: *mut c_void,
        pcb_hash: *mut u32,
        pb_hash: *mut u8,
        dw_flags: u32,
    ) -> i32;
    fn CryptCATAdminEnumCatalogFromHash(
        h_cat_admin: isize,
        pb_hash: *const u8,
        cb_hash: u32,
        dw_flags: u32,
        ph_prev_cat_info: *mut isize,
    ) -> isize;
    fn CryptCATCatalogInfoFromContext(
        h_cat_info: isize,
        ps_cat_info: *mut CatalogInfo,
        dw_flags: u32,
    ) -> i32;
    fn CryptCATAdminReleaseCatalogContext(
        h_cat_admin: isize,
        h_cat_info: isize,
        dw_flags: u32,
    ) -> i32;
    fn CryptCATAdminReleaseContext(h_cat_admin: isize, dw_flags: u32) -> i32;
    fn WTHelperProvDataFromStateData(h_state_data: *mut c_void) -> *mut c_void;
    fn WTHelperGetProvSignerFromChain(
        p_prov_data: *mut c_void,
        idx_signer: u32,
        f_counter_signer: i32,
        idx_counter_signer: u32,
    ) -> *mut CRYPT_PROVIDER_SGNR;
}

/// A catalog admin context, released on drop.
struct CatAdmin(isize);

impl CatAdmin {
    /// `algorithm`: "SHA256", or `None` for the SHA-1 default (older catalogs).
    fn acquire(algorithm: Option<&str>) -> Option<Self> {
        let name: Option<Vec<u16>> =
            algorithm.map(|text| text.encode_utf16().chain(Some(0)).collect());
        let name_ptr = name.as_ref().map_or(ptr::null(), |text| text.as_ptr());
        let mut handle: isize = 0;
        // SAFETY: `handle` is a valid out pointer; `name_ptr` is null or a NUL-terminated
        // UTF-16 string that outlives the call; subsystem and policy may be null.
        let ok = unsafe {
            CryptCATAdminAcquireContext2(&raw mut handle, ptr::null(), name_ptr, ptr::null(), 0)
        };
        (ok != 0 && handle != 0).then_some(Self(handle))
    }
}

impl Drop for CatAdmin {
    fn drop(&mut self) {
        // SAFETY: the handle came from CryptCATAdminAcquireContext2 and is released once.
        unsafe { CryptCATAdminReleaseContext(self.0, 0) };
    }
}

fn verify_catalog(path: &Path) -> Result<Signer, TrustError> {
    // Newer catalogs list SHA-256 member hashes, older ones SHA-1.
    for algorithm in [Some("SHA256"), None] {
        let Some(admin) = CatAdmin::acquire(algorithm) else {
            continue;
        };
        if let Some(result) = verify_in_catalog(&admin, path)? {
            return Ok(result);
        }
    }
    Err(TrustError::NotSigned)
}

/// `Ok(None)` when no catalog of this hash algorithm lists the file.
fn verify_in_catalog(admin: &CatAdmin, path: &Path) -> Result<Option<Signer>, TrustError> {
    let file = open(path)?;
    let mut hash = [0u8; 64];
    let mut hash_len = hash.len() as u32;
    // SAFETY: `admin.0` is a live admin context; the file handle is open for reading for the
    // whole call; `hash` is writable for `hash_len` bytes and `hash_len` is a valid in/out.
    let hashed = unsafe {
        CryptCATAdminCalcHashFromFileHandle2(
            admin.0,
            file.as_raw_handle(),
            &raw mut hash_len,
            hash.as_mut_ptr(),
            0,
        )
    };
    let hash_len_usize = usize::try_from(hash_len).unwrap_or(0);
    if hashed == 0 || hash_len_usize == 0 || hash_len_usize > hash.len() {
        return Err(TrustError::Io("could not hash the file".to_string()));
    }

    let mut previous: isize = 0;
    // SAFETY: `admin.0` is live; `hash` holds `hash_len` valid bytes; `previous` is a valid
    // in/out pointer holding 0 (start of the enumeration).
    let cat_info = unsafe {
        CryptCATAdminEnumCatalogFromHash(admin.0, hash.as_ptr(), hash_len, 0, &raw mut previous)
    };
    if cat_info == 0 {
        return Ok(None);
    }
    let mut catalog = CatalogInfo {
        cb_struct: size_of::<CatalogInfo>() as u32,
        wsz_catalog_file: [0; MAX_PATH],
    };
    // SAFETY: `cat_info` is a live catalog context of `admin`; `catalog` is a writable
    // CATALOG_INFO with cbStruct set.
    let found = unsafe { CryptCATCatalogInfoFromContext(cat_info, &raw mut catalog, 0) };
    let result = match found {
        0 => Err(TrustError::Io(
            "could not read the catalog path".to_string(),
        )),
        _ => verify_member(admin, &catalog, path, &file, &mut hash[..hash_len_usize]),
    };
    // SAFETY: `cat_info` came from CryptCATAdminEnumCatalogFromHash on `admin` and is
    // released once, after its last use above.
    unsafe { CryptCATAdminReleaseCatalogContext(admin.0, cat_info, 0) };
    result.map(Some)
}

fn verify_member(
    admin: &CatAdmin,
    catalog: &CatalogInfo,
    path: &Path,
    file: &File,
    hash: &mut [u8],
) -> Result<Signer, TrustError> {
    // The member tag is the file hash in upper-case hex.
    const HEX: &[u8; 16] = b"0123456789ABCDEF";
    let mut tag_wide: Vec<u16> = Vec::with_capacity(hash.len() * 2 + 1);
    for byte in hash.iter() {
        tag_wide.push(u16::from(HEX[usize::from(byte >> 4)]));
        tag_wide.push(u16::from(HEX[usize::from(byte & 0x0F)]));
    }
    tag_wide.push(0);
    let path_wide = wide(path);
    let mut info = WINTRUST_CATALOG_INFO {
        cbStruct: size_of::<WINTRUST_CATALOG_INFO>() as u32,
        dwCatalogVersion: 0,
        pcwszCatalogFilePath: PCWSTR(catalog.wsz_catalog_file.as_ptr()),
        pcwszMemberTag: PCWSTR(tag_wide.as_ptr()),
        pcwszMemberFilePath: PCWSTR(path_wide.as_ptr()),
        hMemberFile: HANDLE(file.as_raw_handle()),
        pbCalculatedFileHash: hash.as_mut_ptr(),
        cbCalculatedFileHash: hash.len() as u32,
        pcCatalogContext: ptr::null_mut(),
        hCatAdmin: admin.0,
    };
    let subject = WINTRUST_DATA_0 {
        pCatalog: &raw mut info,
    };
    let (common_name, organization) = win_verify_trust(WTD_CHOICE_CATALOG, subject)?;
    Ok(Signer {
        common_name,
        organization,
        catalog: true,
    })
}

/// Runs `WinVerifyTrust` (verify, read the signer, close) on the subject described by `subject`.
fn win_verify_trust(
    choice: WINTRUST_DATA_UNION_CHOICE,
    subject: WINTRUST_DATA_0,
) -> Result<(String, String), TrustError> {
    let mut action = WINTRUST_ACTION_GENERIC_VERIFY_V2;
    let mut data = WINTRUST_DATA {
        cbStruct: size_of::<WINTRUST_DATA>() as u32,
        dwUIChoice: WTD_UI_NONE,
        fdwRevocationChecks: WTD_REVOKE_WHOLECHAIN,
        dwUnionChoice: choice,
        Anonymous: subject,
        dwStateAction: WTD_STATEACTION_VERIFY,
        dwProvFlags: WTD_CACHE_ONLY_URL_RETRIEVAL | WTD_REVOCATION_CHECK_CHAIN_EXCLUDE_ROOT,
        ..Default::default()
    };
    // SAFETY: `data` is a fully initialised WINTRUST_DATA whose union points to subject info
    // that the caller keeps alive for this whole function; no UI is requested.
    let status = unsafe {
        WinVerifyTrust(
            HWND::default(),
            &raw mut action,
            (&raw mut data).cast::<c_void>(),
        )
    };
    let names = match status {
        0 => signer_names(data.hWVTStateData).ok_or(TrustError::NoSignerInfo),
        code => Err(TrustError::Untrusted(code)),
    };
    data.dwStateAction = WTD_STATEACTION_CLOSE;
    // SAFETY: same structure as above; closing releases the state data of the verify call
    // (also after a failed verify, as documented for WTD_STATEACTION_VERIFY).
    unsafe {
        WinVerifyTrust(
            HWND::default(),
            &raw mut action,
            (&raw mut data).cast::<c_void>(),
        )
    };
    names
}

/// CN and O of the leaf certificate of the first signer in the verify state data.
fn signer_names(state: HANDLE) -> Option<(String, String)> {
    // SAFETY: `state` is the hWVTStateData of a successful WTD_STATEACTION_VERIFY that has not
    // been closed yet, so WinTrust keeps the provider data, signer and certificate chain
    // alive; every pointer is checked for null before it is read.
    unsafe {
        let data = WTHelperProvDataFromStateData(state.0);
        if data.is_null() {
            return None;
        }
        let signer = WTHelperGetProvSignerFromChain(data, 0, 0, 0);
        if signer.is_null() || (*signer).csCertChain == 0 || (*signer).pasCertChain.is_null() {
            return None;
        }
        let cert = (*(*signer).pasCertChain).pCert;
        if cert.is_null() {
            return None;
        }
        let common_name = cert_name(cert, CERT_NAME_SIMPLE_DISPLAY_TYPE, ptr::null());
        let organization = cert_name(
            cert,
            CERT_NAME_ATTR_TYPE,
            OID_ORGANIZATION_NAME.as_ptr().cast(),
        );
        Some((common_name, organization))
    }
}

/// One subject name of `cert` (empty when absent).
///
/// # Safety
/// `cert` must point to a live `CERT_CONTEXT`; `type_para` must be null or what
/// `CertGetNameStringW` expects for `kind` (an OID string for `CERT_NAME_ATTR_TYPE`).
unsafe fn cert_name(
    cert: *const windows::Win32::Security::Cryptography::CERT_CONTEXT,
    kind: u32,
    type_para: *const c_void,
) -> String {
    let type_para = (!type_para.is_null()).then_some(type_para);
    let mut buffer = [0u16; 512];
    // SAFETY: guaranteed by the caller for `cert` and `type_para`; `buffer` is a live,
    // writable slice whose length the binding passes to Windows.
    let written = unsafe { CertGetNameStringW(cert, kind, 0, type_para, Some(&mut buffer[..])) };
    let length = usize::try_from(written)
        .unwrap_or(0)
        .saturating_sub(1)
        .min(buffer.len());
    String::from_utf16_lossy(&buffer[..length])
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::windows::parse::nvidia_smi_signer_allowed;
    use std::io::Write;
    use std::path::PathBuf;

    fn system32(name: &str) -> PathBuf {
        let root = std::env::var_os("SystemRoot").unwrap_or_else(|| "C:\\Windows".into());
        PathBuf::from(root).join("System32").join(name)
    }

    /// An OS binary verifies (embedded or catalog) and is signed by Microsoft, but it is not a
    /// signer nvidia-smi may have. This exercises the whole WinVerifyTrust path on the runner.
    #[test]
    fn an_os_binary_verifies_but_is_not_an_nvidia_smi_signer() {
        let signer = verify_file(&system32("ping.exe")).unwrap();
        assert_eq!(signer.organization, "Microsoft Corporation", "{signer:?}");
        assert!(!signer.common_name.is_empty(), "{signer:?}");
        assert!(!nvidia_smi_signer_allowed(&signer), "{signer:?}");
    }

    #[test]
    fn an_unsigned_file_is_refused() {
        // No "MZ" magic: the file is not a PE, so the catalog hash is a flat hash and the
        // outcome does not depend on how Windows treats a malformed PE.
        let path = std::env::temp_dir().join(format!("pulso-trust-{}.bin", std::process::id()));
        let mut file = File::create(&path).unwrap();
        file.write_all(b"this is not a program").unwrap();
        drop(file);
        let result = verify_file(&path);
        let _removed = std::fs::remove_file(&path);
        assert!(
            matches!(
                result,
                Err(TrustError::NotSigned | TrustError::Untrusted(_) | TrustError::Io(_))
            ),
            "{result:?}"
        );
    }

    #[test]
    fn a_missing_file_is_an_io_error() {
        let result = verify_file(&system32("pulso-does-not-exist.exe"));
        assert!(matches!(result, Err(TrustError::Io(_))), "{result:?}");
    }
}
