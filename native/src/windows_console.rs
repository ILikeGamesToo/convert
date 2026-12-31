// SPDX-License-Identifier: GPL-2.0-or-later

//! Console handling for the merged GUI/CLI binary on Windows.
//!
//! The binary is a console-subsystem executable so cmd.exe and PowerShell wait
//! for it and report its exit code, and so CLI output works in any terminal.
//! The manifest (`convert2it.manifest`) tells Windows 11 24H2+ not to allocate
//! a console when the app is started without an inherited one, such as from
//! Explorer, so the GUI still opens without a console window.

use std::{
    ffi::c_void,
    os::windows::process::CommandExt,
    process::{Command, Stdio},
};

const DETACHED_PROCESS: u32 = 0x0000_0008;
const ATTACH_PARENT_PROCESS: u32 = u32::MAX;
const STD_INPUT_HANDLE: u32 = 0xFFFF_FFF6;
const STD_OUTPUT_HANDLE: u32 = 0xFFFF_FFF5;
const STD_ERROR_HANDLE: u32 = 0xFFFF_FFF4;
const GENERIC_READ: u32 = 0x8000_0000;
const GENERIC_WRITE: u32 = 0x4000_0000;
const FILE_SHARE_READ: u32 = 0x0000_0001;
const FILE_SHARE_WRITE: u32 = 0x0000_0002;
const OPEN_EXISTING: u32 = 3;
const DUPLICATE_SAME_ACCESS: u32 = 0x0000_0002;

#[link(name = "kernel32")]
extern "system" {
    fn GetConsoleWindow() -> *mut c_void;
    fn FreeConsole() -> i32;
    fn AttachConsole(process_id: u32) -> i32;
    fn GetStdHandle(std_handle: u32) -> *mut c_void;
    fn SetStdHandle(std_handle: u32, handle: *mut c_void) -> i32;
    fn CreateFileW(
        file_name: *const u16,
        desired_access: u32,
        share_mode: u32,
        security_attributes: *mut c_void,
        creation_disposition: u32,
        flags_and_attributes: u32,
        template_file: *mut c_void,
    ) -> *mut c_void;
    fn DuplicateHandle(
        source_process: *mut c_void,
        source_handle: *mut c_void,
        target_process: *mut c_void,
        target_handle: *mut *mut c_void,
        desired_access: u32,
        inherit_handle: i32,
        options: u32,
    ) -> i32;
    fn GetCurrentProcess() -> *mut c_void;
    fn CloseHandle(handle: *mut c_void) -> i32;
}

fn is_valid(handle: *mut c_void) -> bool {
    !handle.is_null() && handle != usize::MAX as *mut c_void
}

fn wide(name: &str) -> Vec<u16> {
    name.encode_utf16().chain(std::iter::once(0)).collect()
}

/// Returns true when this process should run the GUI itself.
///
/// A process started from a terminal inherits that terminal's console. Handing
/// the GUI to a console-less copy of this executable lets the shell return to
/// its prompt immediately, as it did when the GUI was a separate GUI-subsystem
/// binary, and keeps the window alive if the terminal is closed. The same path
/// covers Windows versions older than 24H2, where Explorer allocates a console
/// because the detached allocation policy is not understood yet.
pub(crate) fn prepare_gui() -> bool {
    if unsafe { GetConsoleWindow() }.is_null() {
        return true;
    }
    let spawned = std::env::current_exe().and_then(|executable| {
        Command::new(executable)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .creation_flags(DETACHED_PROCESS)
            .spawn()
            .map(|_| ())
    });
    match spawned {
        Ok(()) => false,
        Err(_) => {
            unsafe { FreeConsole() };
            true
        }
    }
}

/// Connects CLI output to the parent console when this process has no console
/// of its own but the parent has one, such as `Start-Process convert2it ...`
/// (which asks for a new console and is stopped by the detached policy).
/// Streams the caller redirected to a file or pipe are left alone.
pub(crate) fn attach_parent_console() {
    unsafe {
        if !GetConsoleWindow().is_null() {
            return;
        }
        let saved = [
            (STD_INPUT_HANDLE, GetStdHandle(STD_INPUT_HANDLE)),
            (STD_OUTPUT_HANDLE, GetStdHandle(STD_OUTPUT_HANDLE)),
            (STD_ERROR_HANDLE, GetStdHandle(STD_ERROR_HANDLE)),
        ];
        if saved.iter().all(|(_, handle)| is_valid(*handle)) {
            return;
        }
        // AttachConsole can replace entries in the standard-handle table, so
        // duplicate any stream the caller redirected before attaching.
        let mut duplicates = [(0u32, std::ptr::null_mut::<c_void>()); 3];
        for (index, (std_id, handle)) in saved.iter().enumerate() {
            if is_valid(*handle) {
                let mut duplicate = std::ptr::null_mut();
                if DuplicateHandle(
                    GetCurrentProcess(),
                    *handle,
                    GetCurrentProcess(),
                    &mut duplicate,
                    0,
                    0,
                    DUPLICATE_SAME_ACCESS,
                ) != 0
                {
                    duplicates[index] = (*std_id, duplicate);
                }
            }
        }
        if AttachConsole(ATTACH_PARENT_PROCESS) == 0 {
            for (_, duplicate) in duplicates {
                if !duplicate.is_null() {
                    CloseHandle(duplicate);
                }
            }
            return;
        }
        for (std_id, duplicate) in duplicates {
            if !duplicate.is_null() {
                SetStdHandle(std_id, duplicate);
            }
        }
        for (std_id, handle) in saved {
            if !is_valid(handle) {
                let name = if std_id == STD_INPUT_HANDLE {
                    "CONIN$"
                } else {
                    "CONOUT$"
                };
                let name = wide(name);
                let console = CreateFileW(
                    name.as_ptr(),
                    GENERIC_READ | GENERIC_WRITE,
                    FILE_SHARE_READ | FILE_SHARE_WRITE,
                    std::ptr::null_mut(),
                    OPEN_EXISTING,
                    0,
                    std::ptr::null_mut(),
                );
                if is_valid(console) {
                    SetStdHandle(std_id, console);
                }
            }
        }
    }
}
