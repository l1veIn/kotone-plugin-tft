//! 本机纯用户态系统接口：
//! 1. 通过只读快照与 `NtQueryInformationProcess(ProcessCommandLineInformation)` 读取 `LeagueClientUx.exe` 命令行
//!    （仅需 `PROCESS_QUERY_LIMITED_INFORMATION`，免管理员权限，绝不读进程内存）。
//! 2. 通过标准 Win32 剪贴板 API 复制官方十六进制阵容码（纯用户态，绝不模拟键鼠）。

pub const MAX_PROCESSES: usize = 32;

/// 按进程名（不区分大小写）查找 PID。
pub fn pids_by_name(name: &str) -> Vec<u32> {
    imp::processes()
        .into_iter()
        .filter(|(_, n)| n.eq_ignore_ascii_case(name))
        .map(|(pid, _)| pid)
        .take(MAX_PROCESSES)
        .collect()
}

/// 读取指定进程的完整命令行（只读，不接触进程内存）。
pub fn command_line(pid: u32) -> Option<String> {
    imp::command_line(pid)
}

/// 将 UTF-8 文本写入系统剪贴板（测试环境设置 `KOTONE_TFT_NO_CLIPBOARD=1` 时跳过真实剪贴板写入）。
pub fn copy_to_clipboard(text: &str) -> Result<(), String> {
    if text.is_empty() {
        return Err("空文本无需复制".to_string());
    }
    if std::env::var("KOTONE_TFT_NO_CLIPBOARD").ok().as_deref() == Some("1") {
        return Ok(());
    }
    imp::copy_to_clipboard(text)
}

#[cfg(windows)]
mod imp {
    use windows::Wdk::System::Threading::{NtQueryInformationProcess, PROCESSINFOCLASS};
    use windows::Win32::Foundation::{CloseHandle, HANDLE, HGLOBAL, UNICODE_STRING};
    use windows::Win32::System::DataExchange::{
        CloseClipboard, EmptyClipboard, OpenClipboard, SetClipboardData,
    };
    use windows::Win32::System::Diagnostics::ToolHelp::{
        CreateToolhelp32Snapshot, Process32FirstW, Process32NextW, PROCESSENTRY32W,
        TH32CS_SNAPPROCESS,
    };
    use windows::Win32::System::Memory::{GlobalAlloc, GlobalLock, GlobalUnlock, GMEM_MOVEABLE};
    use windows::Win32::System::Ole::CF_UNICODETEXT;
    use windows::Win32::System::Threading::{OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION};

    pub fn processes() -> Vec<(u32, String)> {
        let mut out = Vec::new();
        // SAFETY: 标准 Toolhelp 只读进程快照，按文档填写 dwSize，使用完毕关闭句柄。
        unsafe {
            let Ok(snapshot) = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) else {
                return out;
            };
            let mut entry = PROCESSENTRY32W {
                dwSize: std::mem::size_of::<PROCESSENTRY32W>() as u32,
                ..Default::default()
            };
            if Process32FirstW(snapshot, &mut entry).is_ok() {
                loop {
                    let len = entry
                        .szExeFile
                        .iter()
                        .position(|&c| c == 0)
                        .unwrap_or(entry.szExeFile.len());
                    out.push((
                        entry.th32ProcessID,
                        String::from_utf16_lossy(&entry.szExeFile[..len]),
                    ));
                    if Process32NextW(snapshot, &mut entry).is_err() {
                        break;
                    }
                }
            }
            let _ = CloseHandle(snapshot);
        }
        out
    }

    const PROCESS_COMMAND_LINE_INFORMATION: PROCESSINFOCLASS = PROCESSINFOCLASS(60);
    const TOO_SMALL: [u32; 3] = [0xC000_0004, 0xC000_0023, 0x8000_0005];

    pub fn command_line(pid: u32) -> Option<String> {
        // SAFETY: 仅申请 PROCESS_QUERY_LIMITED_INFORMATION 只读句柄；缓冲区按系统返回大小 8 字节对齐分配，
        // 并校验 UNICODE_STRING 完整落在缓冲区内部后再解码。
        unsafe {
            let handle = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid).ok()?;
            let mut needed = 0u32;
            let _ = NtQueryInformationProcess(
                handle,
                PROCESS_COMMAND_LINE_INFORMATION,
                std::ptr::null_mut(),
                0,
                &mut needed,
            );
            let mut text = None;
            for _ in 0..2 {
                if (needed as usize) < std::mem::size_of::<UNICODE_STRING>() {
                    break;
                }
                let mut buf = vec![0u64; (needed as usize).div_ceil(8)];
                let size = needed;
                let status = NtQueryInformationProcess(
                    handle,
                    PROCESS_COMMAND_LINE_INFORMATION,
                    buf.as_mut_ptr().cast(),
                    size,
                    &mut needed,
                );
                if status.is_ok() {
                    text = unicode_in(&buf);
                    break;
                }
                if !TOO_SMALL.contains(&(status.0 as u32)) || needed <= size {
                    break;
                }
            }
            let _ = CloseHandle(handle);
            text
        }
    }

    pub(super) fn unicode_in(buf: &[u64]) -> Option<String> {
        let head = std::mem::size_of::<UNICODE_STRING>();
        let bytes = std::mem::size_of_val(buf);
        if bytes < head {
            return None;
        }
        // SAFETY: buf 至少包含一个 UNICODE_STRING 头部且 8 字节对齐。
        let us = unsafe { &*(buf.as_ptr() as *const UNICODE_STRING) };
        let len = usize::from(us.Length);
        if us.Buffer.is_null() || len == 0 || !len.is_multiple_of(2) {
            return None;
        }
        let start = buf.as_ptr() as usize;
        let at = us.Buffer.0 as usize;
        let end = at.checked_add(len)?;
        if at < start + head || end > start + bytes || !at.is_multiple_of(2) {
            return None;
        }
        // SAFETY: [at, at + len) 完整位于 buf 内且按 u16 对齐。
        let chars = unsafe { std::slice::from_raw_parts(us.Buffer.0, len / 2) };
        Some(String::from_utf16_lossy(chars))
    }

    pub fn copy_to_clipboard(text: &str) -> Result<(), String> {
        let wide: Vec<u16> = text.encode_utf16().chain(std::iter::once(0)).collect();
        let byte_len = wide.len() * std::mem::size_of::<u16>();
        // SAFETY: 标准 Win32 剪贴板写入流程，失败时保证解锁与关闭剪贴板。
        unsafe {
            OpenClipboard(None).map_err(|e| format!("无法打开系统剪贴板：{e}"))?;
            let result = (|| -> Result<(), String> {
                EmptyClipboard().map_err(|e| format!("清空剪贴板失败：{e}"))?;
                let hmem: HGLOBAL = GlobalAlloc(GMEM_MOVEABLE, byte_len)
                    .map_err(|e| format!("分配剪贴板内存失败：{e}"))?;
                let ptr = GlobalLock(hmem);
                if ptr.is_null() {
                    return Err("锁定剪贴板内存失败".to_string());
                }
                std::ptr::copy_nonoverlapping(wide.as_ptr(), ptr as *mut u16, wide.len());
                let _ = GlobalUnlock(hmem);
                SetClipboardData(u32::from(CF_UNICODETEXT.0), Some(HANDLE(hmem.0)))
                    .map_err(|e| format!("写入剪贴板数据失败：{e}"))?;
                Ok(())
            })();
            let _ = CloseClipboard();
            result
        }
    }
}

#[cfg(not(windows))]
mod imp {
    pub fn processes() -> Vec<(u32, String)> {
        Vec::new()
    }

    pub fn command_line(_pid: u32) -> Option<String> {
        None
    }

    pub fn copy_to_clipboard(_text: &str) -> Result<(), String> {
        Err("当前平台不支持原生剪贴板写入".to_string())
    }
}

#[cfg(all(test, windows))]
mod tests {
    use super::*;

    #[test]
    fn snapshot_and_command_line_work_on_self() {
        let exe = std::env::current_exe().unwrap();
        let name = exe.file_name().unwrap().to_string_lossy().to_string();
        assert!(pids_by_name(&name).contains(&std::process::id()));
        let cmd = command_line(std::process::id()).expect("应当能读取自身命令行");
        assert!(!cmd.is_empty());
        assert_eq!(command_line(u32::MAX), None);
    }
}
