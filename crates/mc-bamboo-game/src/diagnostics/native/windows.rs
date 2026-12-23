//! Windows：未处理异常的过滤器。写完说明接着交给原来的过滤器和系统，退出码照旧。
//! Windows: the filter for unhandled exceptions. After the note the previous filter and the system
//! carry on, so the exit code stays the same.
use std::{os::windows::ffi::OsStrExt as _, path::Path, ptr::null_mut, sync::OnceLock};

use windows_sys::Win32::{
    Foundation::{CloseHandle, GENERIC_WRITE, HANDLE, INVALID_HANDLE_VALUE},
    Storage::FileSystem::{CREATE_ALWAYS, CreateFileW, FILE_ATTRIBUTE_NORMAL, WriteFile},
    System::{
        Console::{GetStdHandle, STD_ERROR_HANDLE},
        Diagnostics::Debug::{
            EXCEPTION_CONTINUE_SEARCH, EXCEPTION_POINTERS, LPTOP_LEVEL_EXCEPTION_FILTER,
            SetUnhandledExceptionFilter,
        },
        Threading::{GetCurrentThreadId, Sleep},
    },
};

use super::Fault;

pub(super) type NotePath = Vec<u16>;

static BEFORE: OnceLock<LPTOP_LEVEL_EXCEPTION_FILTER> = OnceLock::new();

const ACCESS_VIOLATION: u32 = 0xC000_0005;
const IN_PAGE_ERROR: u32 = 0xC000_0006;

pub(super) fn note_path(path: &Path) -> Option<NotePath> {
    Some(path.as_os_str().encode_wide().chain([0]).collect())
}

pub(super) fn register() {
    let _ = BEFORE.set(unsafe { SetUnhandledExceptionFilter(Some(filter)) });
}

unsafe extern "system" fn filter(info: *const EXCEPTION_POINTERS) -> i32 {
    unsafe {
        if let Some(record) = info.as_ref().and_then(|info| info.ExceptionRecord.as_ref()) {
            let code = record.ExceptionCode as u32;
            let name = match code {
                ACCESS_VIOLATION => Some("ACCESS_VIOLATION"),
                IN_PAGE_ERROR => Some("IN_PAGE_ERROR"),
                0xC000_001D => Some("ILLEGAL_INSTRUCTION"),
                0xC000_0094 => Some("INTEGER_DIVIDE_BY_ZERO"),
                0xC000_00FD => Some("STACK_OVERFLOW"),
                0xE06D_7363 => Some("uncaught C++ exception"),
                _ => None,
            };
            // 这两种的第二个参数是碰的那个地址，别的只有出错的指令。
            // The second parameter of these two is the address touched; others only have the
            // instruction.
            let address = match code {
                ACCESS_VIOLATION | IN_PAGE_ERROR => record.ExceptionInformation[1] as u64,
                _ => record.ExceptionAddress as u64,
            };
            super::write_note(&Fault {
                name,
                code: u64::from(code),
                address: Some(address),
            });
        }
        match BEFORE.get() {
            Some(Some(before)) => before(info),
            _ => EXCEPTION_CONTINUE_SEARCH,
        }
    }
}

pub(super) fn thread() -> usize {
    unsafe { GetCurrentThreadId() as usize }
}

pub(super) fn pause() {
    unsafe { Sleep(1) };
}

/// 先写文件：控制台里选中了文字时，往标准错误写会一直堵着。
/// The file goes first: writing to a console blocks for as long as text is selected in it.
pub(super) fn write(path: &NotePath, note: &[u8]) {
    unsafe {
        let file = CreateFileW(
            path.as_ptr(),
            GENERIC_WRITE,
            0,
            null_mut(),
            CREATE_ALWAYS,
            FILE_ATTRIBUTE_NORMAL,
            null_mut(),
        );
        if file != INVALID_HANDLE_VALUE {
            put(file, note);
            CloseHandle(file);
        }
        put(GetStdHandle(STD_ERROR_HANDLE), note);
    }
}

unsafe fn put(file: HANDLE, note: &[u8]) {
    // 界面程序没有标准错误。 / A windowed program has no standard error.
    if file.is_null() || file == INVALID_HANDLE_VALUE {
        return;
    }
    let mut wrote = 0;
    let _ = unsafe {
        WriteFile(
            file,
            note.as_ptr(),
            note.len() as u32,
            &mut wrote,
            null_mut(),
        )
    };
}
