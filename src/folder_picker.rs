//! Native folder picker. The dialog is an OS window, never an in-app text
//! field: Windows uses `IFileOpenDialog` with `FOS_PICKFOLDERS`; other desktop
//! systems fall back to the usual system dialog commands.

use std::path::PathBuf;

/// The owner window for the dialog, captured on the UI thread before the
/// picker starts. Zero means no owner.
#[cfg(windows)]
pub fn owner_window() -> isize {
    unsafe { windows_sys::Win32::UI::WindowsAndMessaging::GetForegroundWindow() as isize }
}

#[cfg(not(windows))]
pub fn owner_window() -> isize {
    0
}

/// Opens the system folder picker. `Ok(None)` means the person cancelled.
/// Runs blocking; callers start it on a dedicated thread.
#[cfg(windows)]
pub fn pick_folder(owner: isize) -> Result<Option<PathBuf>, String> {
    use windows_sys::Win32::Foundation::HWND;
    use windows_sys::Win32::System::Com::{
        COINIT_APARTMENTTHREADED, COINIT_DISABLE_OLE1DDE, CoInitializeEx, CoUninitialize,
    };

    let initialized = unsafe { CoInitializeEx(std::ptr::null(), (COINIT_APARTMENTTHREADED | COINIT_DISABLE_OLE1DDE) as u32) };
    if initialized < 0 {
        return Err(format!("COM initialization failed ({})", com_code(initialized)));
    }
    let result = unsafe { show_folder_dialog(owner as HWND) };
    unsafe { CoUninitialize() };
    result
}

#[cfg(windows)]
fn com_code(hr: windows_sys::core::HRESULT) -> String {
    format!("0x{:08X}", hr as u32)
}

#[cfg(windows)]
mod win {
    use super::com_code;
    use std::ffi::c_void;
    use std::ptr;
    use windows_sys::core::{GUID, HRESULT, PCWSTR};
    use windows_sys::Win32::Foundation::{ERROR_CANCELLED, HWND};
    use windows_sys::Win32::System::Com::{CLSCTX_INPROC_SERVER, CoCreateInstance, CoTaskMemFree};
    use windows_sys::Win32::UI::Shell::{
        FOS_FORCEFILESYSTEM, FOS_NOCHANGEDIR, FOS_PATHMUSTEXIST, FOS_PICKFOLDERS, FileOpenDialog, SIGDN_FILESYSPATH,
    };

    pub const IID_IFILEOPENDIALOG: GUID = GUID::from_u128(0xd57c7288_d4ad_4768_be02_9d969532d960);
    pub const IID_ISHELLITEM: GUID = GUID::from_u128(0x43826d1e_e718_42ee_bc55_a1e261c37bfe);
    pub const HRESULT_CANCELLED: HRESULT = (0x8007_0000u32 | ERROR_CANCELLED) as HRESULT;

    #[repr(C)]
    pub struct IFileDialogVtbl {
        pub query_interface: unsafe extern "system" fn(*mut c_void, *const GUID, *mut *mut c_void) -> HRESULT,
        pub add_ref: unsafe extern "system" fn(*mut c_void) -> u32,
        pub release: unsafe extern "system" fn(*mut c_void) -> u32,
        pub show: unsafe extern "system" fn(*mut c_void, HWND) -> HRESULT,
        pub _set_file_types: *const c_void,
        pub _set_file_type_index: *const c_void,
        pub _get_file_type_index: *const c_void,
        pub _advise: *const c_void,
        pub _unadvise: *const c_void,
        pub set_options: unsafe extern "system" fn(*mut c_void, u32) -> HRESULT,
        pub _get_options: *const c_void,
        pub _set_default_folder: *const c_void,
        pub _set_folder: *const c_void,
        pub _get_folder: *const c_void,
        pub _get_current_selection: *const c_void,
        pub _set_file_name: *const c_void,
        pub _get_file_name: *const c_void,
        pub set_title: unsafe extern "system" fn(*mut c_void, PCWSTR) -> HRESULT,
        pub _set_ok_button_label: *const c_void,
        pub _set_file_name_label: *const c_void,
        pub get_result: unsafe extern "system" fn(*mut c_void, *mut *mut c_void) -> HRESULT,
    }

    #[repr(C)]
    pub struct IShellItemVtbl {
        pub query_interface: unsafe extern "system" fn(*mut c_void, *const GUID, *mut *mut c_void) -> HRESULT,
        pub add_ref: unsafe extern "system" fn(*mut c_void) -> u32,
        pub release: unsafe extern "system" fn(*mut c_void) -> u32,
        pub _bind_to_handler: *const c_void,
        pub _get_parent: *const c_void,
        pub get_display_name: unsafe extern "system" fn(*mut c_void, i32, *mut *mut u16) -> HRESULT,
    }

    pub unsafe fn show(owner: HWND) -> Result<Option<std::path::PathBuf>, String> {
        let mut dialog: *mut c_void = ptr::null_mut();
        let hr = unsafe {
            CoCreateInstance(
                &FileOpenDialog,
                ptr::null_mut(),
                CLSCTX_INPROC_SERVER,
                &IID_IFILEOPENDIALOG,
                &mut dialog,
            )
        };
        if hr < 0 || dialog.is_null() {
            return Err(format!("creating the folder dialog failed ({})", com_code(hr)));
        }
        let vtbl = unsafe { &**(dialog as *mut *const IFileDialogVtbl) };
        let options = FOS_PICKFOLDERS | FOS_FORCEFILESYSTEM | FOS_PATHMUSTEXIST | FOS_NOCHANGEDIR;
        let hr = unsafe { (vtbl.set_options)(dialog, options) };
        if hr < 0 {
            unsafe { (vtbl.release)(dialog) };
            return Err(format!("configuring the folder dialog failed ({})", com_code(hr)));
        }
        let title: Vec<u16> = "Add project folder".encode_utf16().chain(std::iter::once(0)).collect();
        let hr = unsafe { (vtbl.set_title)(dialog, title.as_ptr()) };
        if hr < 0 {
            unsafe { (vtbl.release)(dialog) };
            return Err(format!("setting the folder dialog title failed ({})", com_code(hr)));
        }
        let hr = unsafe { (vtbl.show)(dialog, owner) };
        if hr < 0 {
            unsafe { (vtbl.release)(dialog) };
            if hr == HRESULT_CANCELLED {
                return Ok(None);
            }
            return Err(format!("the folder dialog failed ({})", com_code(hr)));
        }
        let mut item: *mut c_void = ptr::null_mut();
        let hr = unsafe { (vtbl.get_result)(dialog, &mut item) };
        unsafe { (vtbl.release)(dialog) };
        if hr < 0 || item.is_null() {
            return Err(format!("reading the chosen folder failed ({})", com_code(hr)));
        }
        let item_vtbl = unsafe { &**(item as *mut *const IShellItemVtbl) };
        let mut raw: *mut u16 = ptr::null_mut();
        let hr = unsafe { (item_vtbl.get_display_name)(item, SIGDN_FILESYSPATH, &mut raw) };
        unsafe { (item_vtbl.release)(item) };
        if hr < 0 || raw.is_null() {
            return Err(format!("reading the folder path failed ({})", com_code(hr)));
        }
        let mut len = 0usize;
        while unsafe { *raw.add(len) } != 0 {
            len += 1;
        }
        let path = String::from_utf16_lossy(unsafe { std::slice::from_raw_parts(raw, len) });
        unsafe { CoTaskMemFree(raw as *const c_void) };
        if path.is_empty() { Ok(None) } else { Ok(Some(std::path::PathBuf::from(path))) }
    }
}

#[cfg(windows)]
unsafe fn show_folder_dialog(owner: windows_sys::Win32::Foundation::HWND) -> Result<Option<PathBuf>, String> {
    unsafe { win::show(owner) }
}

#[cfg(not(windows))]
pub fn pick_folder(_owner: isize) -> Result<Option<PathBuf>, String> {
    let candidates: &[(&str, &[&str])] = if cfg!(target_os = "macos") {
        &[("osascript", &["-e", "POSIX path of (choose folder with prompt \"Add project folder\")"])]
    } else {
        &[
            ("zenity", &["--file-selection", "--directory", "--title=Add project folder"]),
            ("kdialog", &["--getexistingdirectory", ".", "--title", "Add project folder"]),
        ]
    };
    for (program, args) in candidates {
        let Ok(output) = std::process::Command::new(program).args(*args).output() else { continue };
        if output.status.success() {
            let path = String::from_utf8_lossy(&output.stdout).trim().to_owned();
            if !path.is_empty() {
                return Ok(Some(PathBuf::from(path)));
            }
            return Ok(None);
        }
        if output.status.code() == Some(1) {
            return Ok(None);
        }
    }
    Err("No native folder dialog is available on this system.".to_owned())
}
