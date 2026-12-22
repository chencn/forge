//! 子进程输出管道。标准库创建的读端支持重叠 I/O，可以同时等待数据和停止事件。

use std::io;
use std::os::windows::io::{AsRawHandle, BorrowedHandle, FromRawHandle, OwnedHandle};
use std::ptr;

use windows_sys::Win32::Foundation::{
    ERROR_IO_PENDING, ERROR_OPERATION_ABORTED, WAIT_FAILED, WAIT_OBJECT_0, WAIT_TIMEOUT,
};
use windows_sys::Win32::Storage::FileSystem::ReadFile;
use windows_sys::Win32::System::IO::{CancelIoEx, GetOverlappedResult, OVERLAPPED};
use windows_sys::Win32::System::Threading::{
    CreateEventW, INFINITE, SetEvent, WaitForMultipleObjects, WaitForSingleObject,
};

/// 同一命令的所有输出管道共用的停止事件。
#[derive(Debug)]
pub struct PipeStop(OwnedHandle);

impl PipeStop {
    /// 创建初始未触发的手动复位事件。
    ///
    /// # Errors
    ///
    /// 创建失败时返回系统错误。
    #[allow(unsafe_code)]
    pub fn new() -> io::Result<Self> {
        // SAFETY: 默认的安全属性，不命名。非空句柄交给 OwnedHandle 独占。
        unsafe {
            let event = CreateEventW(ptr::null(), 1, 0, ptr::null());
            if event.is_null() {
                return Err(io::Error::last_os_error());
            }
            Ok(Self(OwnedHandle::from_raw_handle(event)))
        }
    }

    /// 唤醒所有等待管道数据的读者。
    #[allow(unsafe_code)]
    pub fn stop(&self) {
        // SAFETY: 事件句柄由 self 持有。
        unsafe { SetEvent(self.0.as_raw_handle()) };
    }

    /// 从独占的子进程读端接收数据。停止或写端关闭时返回 0。
    ///
    /// # Errors
    ///
    /// 超过指定毫秒数返回超时，读取或等待失败时返回系统错误。
    #[allow(unsafe_code)]
    pub fn read(
        &self,
        pipe: BorrowedHandle<'_>,
        buf: &mut [u8],
        wait: Option<u32>,
    ) -> io::Result<usize> {
        let handle = pipe.as_raw_handle();
        let handles = [self.0.as_raw_handle(), handle];
        let len = u32::try_from(buf.len()).unwrap_or(u32::MAX);
        let mut n = 0;
        // SAFETY: 每个读端只有一个未决操作，使用管道本身作为等待对象。操作完成前不移动
        // OVERLAPPED 或释放缓冲区。即使等待失败也要取消并等系统确认操作结束。
        unsafe {
            if WaitForSingleObject(self.0.as_raw_handle(), 0) == WAIT_OBJECT_0 {
                return Ok(0);
            }
            let mut op: OVERLAPPED = std::mem::zeroed();
            let op = &raw mut op;
            if ReadFile(handle, buf.as_mut_ptr(), len, &mut n, op) != 0 {
                return Ok(n as usize);
            }
            let mut error = io::Error::last_os_error();
            if error.raw_os_error() == Some(ERROR_IO_PENDING as i32) {
                let result =
                    WaitForMultipleObjects(2, handles.as_ptr(), 0, wait.unwrap_or(INFINITE));
                let failed = (result == WAIT_FAILED).then(io::Error::last_os_error);
                if result != WAIT_OBJECT_0 + 1 {
                    CancelIoEx(handle, op);
                }
                if GetOverlappedResult(handle, op, &mut n, 1) != 0 {
                    return Ok(n as usize);
                }
                error = io::Error::last_os_error();
                if error.raw_os_error() == Some(ERROR_OPERATION_ABORTED as i32) {
                    if let Some(error) = failed {
                        return Err(error);
                    }
                    if result == WAIT_TIMEOUT {
                        return Err(io::ErrorKind::TimedOut.into());
                    }
                    return Ok(0);
                }
            }
            if error.kind() == io::ErrorKind::BrokenPipe {
                Ok(0)
            } else {
                Err(error)
            }
        }
    }
}
