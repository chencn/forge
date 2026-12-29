//! 本机命令的 Windows 作业对象。进程号可以被复用，作业句柄始终只指向原来的一组进程。

use std::os::windows::io::{AsHandle, AsRawHandle, FromRawHandle, OwnedHandle};
use std::os::windows::process::CommandExt;
use std::process::{Child, Command};
use std::sync::OnceLock;

use windows_sys::Win32::Foundation::{HANDLE, NTSTATUS, RtlNtStatusToDosError};
use windows_sys::Win32::System::JobObjects::{
    AssignProcessToJobObject, CreateJobObjectW, JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
    JOBOBJECT_EXTENDED_LIMIT_INFORMATION, JobObjectExtendedLimitInformation,
    SetInformationJobObject, TerminateJobObject,
};
use windows_sys::Win32::System::LibraryLoader::{GetModuleHandleA, GetProcAddress};
use windows_sys::Win32::System::Threading::{CREATE_NO_WINDOW, CREATE_SUSPENDED, TerminateProcess};

type ResumeProcess = unsafe extern "system" fn(HANDLE) -> NTSTATUS;

/// 稳定版标准库不提供主线程句柄。按需解析系统的进程恢复入口，不支持时仍可正常启动命令。
#[allow(unsafe_code)]
fn resume_process() -> Option<ResumeProcess> {
    static RESUME: OnceLock<Option<ResumeProcess>> = OnceLock::new();
    *RESUME.get_or_init(|| {
        // SAFETY: ntdll 随进程加载，函数地址在进程存续期间有效，签名与 NtResumeProcess 一致。
        unsafe {
            let module = GetModuleHandleA(c"ntdll.dll".as_ptr().cast());
            if module.is_null() {
                return None;
            }
            let address = GetProcAddress(module, c"NtResumeProcess".as_ptr().cast())?;
            Some(std::mem::transmute::<
                unsafe extern "system" fn() -> isize,
                ResumeProcess,
            >(address))
        }
    })
}

/// 命令及其派生的进程。系统不允许嵌套作业时保留命令本身的句柄。
#[derive(Debug)]
pub struct ProcessJob(Target);

#[derive(Debug)]
enum Target {
    Job(OwnedHandle),
    Process(OwnedHandle),
}

impl ProcessJob {
    /// 在命令派生子进程前将它加入作业。正常结束时允许已脱离管道的辅助程序继续运行。
    ///
    /// # Errors
    ///
    /// 无法启动、保留进程句柄或恢复执行时返回系统错误，并回收尚未运行的命令。
    #[allow(unsafe_code)]
    pub fn spawn(command: &mut Command) -> std::io::Result<(Child, Self)> {
        let resume = resume_process();
        let flags = if resume.is_some() {
            CREATE_SUSPENDED
        } else {
            0
        };
        let result = command.creation_flags(CREATE_NO_WINDOW | flags).spawn();
        command.creation_flags(CREATE_NO_WINDOW);
        let mut child = result?;
        let attached = Self::attach(&child).and_then(|job| {
            if let Some(resume) = resume {
                // SAFETY: 句柄属于刚创建的挂起进程，调用期间一直有效。
                let status = unsafe { resume(child.as_raw_handle()) };
                if status < 0 {
                    // SAFETY: status 是系统调用返回的 NTSTATUS。
                    let error = unsafe { RtlNtStatusToDosError(status) };
                    return Err(std::io::Error::from_raw_os_error(error as i32));
                }
            }
            Ok(job)
        });
        match attached {
            Ok(job) => Ok((child, job)),
            Err(error) => {
                let _ = child.kill();
                let _ = child.wait();
                Err(error)
            }
        }
    }

    fn attach(child: &Child) -> std::io::Result<Self> {
        if let Some(job) = Self::create(child, false) {
            return Ok(job);
        }
        child
            .as_handle()
            .try_clone_to_owned()
            .map(|handle| Self(Target::Process(handle)))
    }

    /// 远端服务断开时还要随作业关闭清理全部子进程；作业对象不可用时退回子进程句柄。
    pub(crate) fn for_server(child: &Child) -> Option<Self> {
        Self::create(child, true).or_else(|| {
            child
                .as_handle()
                .try_clone_to_owned()
                .ok()
                .map(|handle| Self(Target::Process(handle)))
        })
    }

    #[allow(unsafe_code)]
    fn create(child: &Child, kill_on_close: bool) -> Option<Self> {
        // SAFETY: 默认的安全属性，不命名。失败时返回空句柄。
        let raw = unsafe { CreateJobObjectW(std::ptr::null(), std::ptr::null()) };
        if raw.is_null() {
            return None;
        }
        // SAFETY: 句柄刚建立，所有权交给 job。
        let job = unsafe { OwnedHandle::from_raw_handle(raw) };
        if kill_on_close {
            // SAFETY: 全零表示没有限制。
            let mut limits: JOBOBJECT_EXTENDED_LIMIT_INFORMATION = unsafe { std::mem::zeroed() };
            limits.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
            let size = u32::try_from(std::mem::size_of_val(&limits)).ok()?;
            // SAFETY: 指针指向大小为 size 的有效结构，调用期间不被修改。
            if unsafe {
                SetInformationJobObject(
                    raw,
                    JobObjectExtendedLimitInformation,
                    std::ptr::from_ref(&limits).cast(),
                    size,
                )
            } == 0
            {
                return None;
            }
        }
        // SAFETY: 两个句柄分别由 job 和 child 持有，调用期间有效。
        let assigned = unsafe { AssignProcessToJobObject(raw, child.as_raw_handle()) };
        (assigned != 0).then_some(Self(Target::Job(job)))
    }

    /// 请求终止命令及其子进程，不等待它们退出。没有作业时只结束命令本身。
    #[allow(unsafe_code)]
    pub fn terminate(&self) {
        // SAFETY: 句柄由 self 持有，类型与相应的系统调用匹配。
        unsafe {
            match &self.0 {
                Target::Job(job) => TerminateJobObject(job.as_raw_handle(), 1),
                Target::Process(process) => TerminateProcess(process.as_raw_handle(), 1),
            };
        }
    }
}
