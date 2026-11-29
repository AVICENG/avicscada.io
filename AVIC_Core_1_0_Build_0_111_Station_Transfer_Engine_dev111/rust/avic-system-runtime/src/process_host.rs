//! OS process containment and executable integrity checks for native workers.
use sha2::{Digest, Sha256};
use std::fs::File;
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
#[cfg(unix)]
use std::process::Child;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct VerifiedExecutable { canonical_path: PathBuf }
impl VerifiedExecutable {
    pub fn verify(path: &Path, expected_sha256: &str) -> io::Result<Self> {
        if expected_sha256.len()!=64 || !expected_sha256.bytes().all(|b| b.is_ascii_hexdigit()) {
            return Err(io::Error::new(io::ErrorKind::InvalidInput,"expected executable SHA-256 must contain 64 hexadecimal characters"));
        }
        let canonical_path=path.canonicalize()?;
        if !canonical_path.is_file() { return Err(io::Error::new(io::ErrorKind::InvalidInput,"worker executable is not a regular file")); }
        if !sha256_file(&canonical_path)?.eq_ignore_ascii_case(expected_sha256) {
            return Err(io::Error::new(io::ErrorKind::PermissionDenied,"worker executable SHA-256 does not match the trusted launch descriptor"));
        }
        Ok(Self{canonical_path})
    }
    pub fn path(&self)->&Path { &self.canonical_path }
}
fn sha256_file(path:&Path)->io::Result<String>{
    let mut f=File::open(path)?; let mut h=Sha256::new(); let mut b=[0u8;65536];
    loop { let n=f.read(&mut b)?; if n==0 {break;} h.update(&b[..n]); }
    Ok(format!("{:x}",h.finalize()))
}
#[derive(Clone,Copy,Debug)]
pub(crate) struct ProcessExit{code:Option<i32>}
impl ProcessExit{pub(crate) fn code(self)->Option<i32>{self.code}}

pub(crate) struct WorkerProcess{
    #[cfg(unix)] child:Child,
    #[cfg(windows)] process_handle:windows_sys::Win32::Foundation::HANDLE,
    pid:u32,
    stdin:Option<Box<dyn Write+Send>>,
    stdout:Option<Box<dyn Read+Send>>,
    stderr:Option<Box<dyn Read+Send>>,
}
impl WorkerProcess{
    pub(crate) fn spawn(path:&Path,args:&[std::ffi::OsString])->io::Result<(Self,ProcessContainment)>{
        #[cfg(unix)]{
            use std::os::unix::process::CommandExt;
            use std::process::{Command,Stdio};
            let mut c=Command::new(path); c.args(args).stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped()); c.process_group(0);
            let mut child=c.spawn()?; let pid=child.id();
            let containment=ProcessContainment{process_group_id:pid as i32};
            let stdin=child.stdin.take().ok_or_else(||io::Error::other("worker stdin pipe missing"))?;
            let stdout=child.stdout.take().ok_or_else(||io::Error::other("worker stdout pipe missing"))?;
            let stderr=child.stderr.take().ok_or_else(||io::Error::other("worker stderr pipe missing"))?;
            Ok((Self{child,pid,stdin:Some(Box::new(stdin)),stdout:Some(Box::new(stdout)),stderr:Some(Box::new(stderr))},containment))
        }
        #[cfg(windows)]{windows_spawn(path,args)}
    }
    pub(crate) fn id(&self)->u32{self.pid}
    pub(crate) fn take_stdin(&mut self)->Option<Box<dyn Write+Send>>{self.stdin.take()}
    pub(crate) fn take_stdout(&mut self)->Option<Box<dyn Read+Send>>{self.stdout.take()}
    pub(crate) fn take_stderr(&mut self)->Option<Box<dyn Read+Send>>{self.stderr.take()}
    pub(crate) fn try_wait(&mut self)->io::Result<Option<ProcessExit>>{
        #[cfg(unix)]{self.child.try_wait().map(|s|s.map(|v|ProcessExit{code:v.code()}))}
        #[cfg(windows)]unsafe{
            use windows_sys::Win32::Foundation::{WAIT_OBJECT_0,WAIT_TIMEOUT};
            use windows_sys::Win32::System::Threading::{GetExitCodeProcess,WaitForSingleObject};
            match WaitForSingleObject(self.process_handle,0){
                WAIT_TIMEOUT=>Ok(None), WAIT_OBJECT_0=>{let mut code=0u32;if GetExitCodeProcess(self.process_handle,&mut code)==0{return Err(io::Error::last_os_error());}Ok(Some(ProcessExit{code:Some(code as i32)}))},
                _=>Err(io::Error::last_os_error())
            }
        }
    }
    pub(crate) fn wait(&mut self)->io::Result<ProcessExit>{
        #[cfg(unix)]{self.child.wait().map(|v|ProcessExit{code:v.code()})}
        #[cfg(windows)]unsafe{
            use windows_sys::Win32::System::Threading::{GetExitCodeProcess,WaitForSingleObject,INFINITE};
            if WaitForSingleObject(self.process_handle,INFINITE)==u32::MAX{return Err(io::Error::last_os_error());}
            let mut code=0u32;if GetExitCodeProcess(self.process_handle,&mut code)==0{return Err(io::Error::last_os_error());}
            Ok(ProcessExit{code:Some(code as i32)})
        }
    }
    pub(crate) fn kill(&mut self)->io::Result<()>{
        #[cfg(unix)]{self.child.kill()}
        #[cfg(windows)]unsafe{
            if windows_sys::Win32::System::Threading::TerminateProcess(self.process_handle,1)==0{
                let e=io::Error::last_os_error();if self.try_wait()?.is_some(){Ok(())}else{Err(e)}
            }else{Ok(())}
        }
    }
}
#[cfg(windows)]
impl Drop for WorkerProcess{fn drop(&mut self){unsafe{windows_sys::Win32::Foundation::CloseHandle(self.process_handle);}}}

pub(crate) struct ProcessContainment{
    #[cfg(unix)] process_group_id:i32,
    #[cfg(windows)] job:windows_sys::Win32::Foundation::HANDLE,
}
impl ProcessContainment{
    pub(crate) fn terminate(&self,child:&mut WorkerProcess)->io::Result<()>{
        #[cfg(unix)]{
            let r=unsafe{libc::kill(-self.process_group_id,libc::SIGKILL)};
            if r==0{Ok(())}else{let e=io::Error::last_os_error();if e.raw_os_error()==Some(libc::ESRCH){let _=child.try_wait()?;Ok(())}else{Err(e)}}
        }
        #[cfg(windows)]{let _=child;Ok(())}
    }
}
impl Drop for ProcessContainment{fn drop(&mut self){#[cfg(windows)]unsafe{windows_sys::Win32::Foundation::CloseHandle(self.job);}}}

#[cfg(windows)]
fn windows_spawn(path:&Path,args:&[std::ffi::OsString])->io::Result<(WorkerProcess,ProcessContainment)>{
    use std::mem::{size_of,zeroed};
    use std::os::windows::ffi::OsStrExt;
    use std::os::windows::io::{FromRawHandle,RawHandle};
    use std::ptr::{null,null_mut};
    use windows_sys::Win32::Foundation::{CloseHandle,HANDLE,HANDLE_FLAG_INHERIT};
    use windows_sys::Win32::Security::SECURITY_ATTRIBUTES;
    use windows_sys::Win32::System::JobObjects::{CreateJobObjectW,IsProcessInJob,SetInformationJobObject,JobObjectExtendedLimitInformation,JOBOBJECT_EXTENDED_LIMIT_INFORMATION,JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE};
    use windows_sys::Win32::System::Pipes::CreatePipe;
    use windows_sys::Win32::System::Threading::{CreateProcessW,DeleteProcThreadAttributeList,InitializeProcThreadAttributeList,ResumeThread,TerminateProcess,UpdateProcThreadAttribute,WaitForSingleObject,PROCESS_INFORMATION,STARTUPINFOEXW,STARTUPINFOW,STARTF_USESTDHANDLES,CREATE_SUSPENDED,EXTENDED_STARTUPINFO_PRESENT,PROC_THREAD_ATTRIBUTE_HANDLE_LIST,PROC_THREAD_ATTRIBUTE_JOB_LIST};
    struct Owned(HANDLE);
    impl Owned{fn new(h:HANDLE)->io::Result<Self>{if h.is_null(){Err(io::Error::last_os_error())}else{Ok(Self(h))}}fn raw(&self)->HANDLE{self.0}fn into_raw(self)->HANDLE{let h=self.0;std::mem::forget(self);h}}
    impl Drop for Owned{fn drop(&mut self){if !self.0.is_null(){unsafe{CloseHandle(self.0);}}}}
    let job=Owned::new(unsafe{CreateJobObjectW(null(),null())})?;
    let mut limits:JOBOBJECT_EXTENDED_LIMIT_INFORMATION=unsafe{zeroed()};
    limits.BasicLimitInformation.LimitFlags=JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
    if unsafe{SetInformationJobObject(job.raw(),JobObjectExtendedLimitInformation,&limits as *const _ as *const core::ffi::c_void,size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>() as u32)}==0{return Err(io::Error::last_os_error());}
    let mut sa:SECURITY_ATTRIBUTES=unsafe{zeroed()};sa.nLength=size_of::<SECURITY_ATTRIBUTES>() as u32;sa.bInheritHandle=1;
    let(mut ci,mut pi,mut po,mut co,mut pe,mut ce)=(null_mut(),null_mut(),null_mut(),null_mut(),null_mut(),null_mut());
    let ok=unsafe{CreatePipe(&mut ci,&mut pi,&sa,0)!=0&&CreatePipe(&mut po,&mut co,&sa,0)!=0&&CreatePipe(&mut pe,&mut ce,&sa,0)!=0};
    if !ok{for h in [ci,pi,po,co,pe,ce]{if !h.is_null(){unsafe{CloseHandle(h);}}}return Err(io::Error::last_os_error());}
    let child_in=Owned::new(ci)?;let parent_in=Owned::new(pi)?;let parent_out=Owned::new(po)?;let child_out=Owned::new(co)?;let parent_err=Owned::new(pe)?;let child_err=Owned::new(ce)?;
    for h in [parent_in.raw(),parent_out.raw(),parent_err.raw()]{if unsafe{windows_sys::Win32::Foundation::SetHandleInformation(h,HANDLE_FLAG_INHERIT,0)}==0{return Err(io::Error::last_os_error());}}
    let mut bytes=0usize;unsafe{InitializeProcThreadAttributeList(null_mut(),2,0,&mut bytes);}
    if bytes==0{return Err(io::Error::last_os_error());}
    let mut storage=vec![0usize;(bytes+size_of::<usize>()-1)/size_of::<usize>()];
    let attrs=storage.as_mut_ptr() as *mut core::ffi::c_void;
    if unsafe{InitializeProcThreadAttributeList(attrs,2,0,&mut bytes)}==0{return Err(io::Error::last_os_error());}
    struct AttrGuard(*mut core::ffi::c_void);
    impl Drop for AttrGuard{fn drop(&mut self){unsafe{DeleteProcThreadAttributeList(self.0);}}}
    let _attrs=AttrGuard(attrs);
    let j=job.raw();let handles=[child_in.raw(),child_out.raw(),child_err.raw()];
    if unsafe{UpdateProcThreadAttribute(attrs,0,PROC_THREAD_ATTRIBUTE_JOB_LIST as usize,&j as *const _ as *const core::ffi::c_void,size_of::<HANDLE>(),null_mut(),null())}==0{return Err(io::Error::last_os_error());}
    if unsafe{UpdateProcThreadAttribute(attrs,0,PROC_THREAD_ATTRIBUTE_HANDLE_LIST as usize,handles.as_ptr() as *const core::ffi::c_void,size_of::<[HANDLE;3]>(),null_mut(),null())}==0{return Err(io::Error::last_os_error());}
    let mut si:STARTUPINFOEXW=unsafe{zeroed()};si.StartupInfo.cb=size_of::<STARTUPINFOEXW>() as u32;si.StartupInfo.dwFlags=STARTF_USESTDHANDLES;si.StartupInfo.hStdInput=child_in.raw();si.StartupInfo.hStdOutput=child_out.raw();si.StartupInfo.hStdError=child_err.raw();si.lpAttributeList=attrs;
    let mut cmd=Vec::<u16>::new();append_windows_arg(&mut cmd,path.as_os_str());for a in args{cmd.push(32);append_windows_arg(&mut cmd,a);}cmd.push(0);
    let app:Vec<u16>=path.as_os_str().encode_wide().chain(std::iter::once(0)).collect();
    let mut info:PROCESS_INFORMATION=unsafe{zeroed()};
    if unsafe{CreateProcessW(app.as_ptr(),cmd.as_mut_ptr(),null(),null(),1,CREATE_SUSPENDED|EXTENDED_STARTUPINFO_PRESENT,null(),null(),&si as *const _ as *const STARTUPINFOW,&mut info)}==0{return Err(io::Error::last_os_error());}
    let process=Owned::new(info.hProcess)?;let thread=Owned::new(info.hThread)?;
    drop(child_in);drop(child_out);drop(child_err);
    let mut in_job=0;
    if unsafe{IsProcessInJob(process.raw(),job.raw(),&mut in_job)}==0||in_job==0{
        unsafe{TerminateProcess(process.raw(),1);WaitForSingleObject(process.raw(),5000);}
        return Err(io::Error::new(io::ErrorKind::PermissionDenied,"Worker was not verified in Job Object before ResumeThread"));
    }
    let previous_suspend_count = unsafe { ResumeThread(thread.raw()) };
    if previous_suspend_count != 1 {
        let error = if previous_suspend_count == u32::MAX {
            io::Error::last_os_error()
        } else {
            io::Error::new(io::ErrorKind::PermissionDenied, "Worker primary thread was not suspended exactly once")
        };
        unsafe { TerminateProcess(process.raw(), 1); WaitForSingleObject(process.raw(), 5000); }
        return Err(error);
    }
    drop(thread);
    let ph=process.into_raw();let containment=ProcessContainment{job:job.into_raw()};
    let stdin=unsafe{File::from_raw_handle(parent_in.into_raw() as RawHandle)};
    let stdout=unsafe{File::from_raw_handle(parent_out.into_raw() as RawHandle)};
    let stderr=unsafe{File::from_raw_handle(parent_err.into_raw() as RawHandle)};
    Ok((WorkerProcess{process_handle:ph,pid:info.dwProcessId,stdin:Some(Box::new(stdin)),stdout:Some(Box::new(stdout)),stderr:Some(Box::new(stderr))},containment))
}
#[cfg(windows)]
fn append_windows_arg(out:&mut Vec<u16>,arg:&std::ffi::OsStr){
    use std::os::windows::ffi::OsStrExt;
    let w:Vec<u16>=arg.encode_wide().collect();
    if !w.is_empty()&&!w.iter().any(|c|*c==32||*c==9||*c==34){out.extend(w);return;}
    out.push(34);let mut slashes=0usize;
    for c in w{if c==92{slashes+=1;}else if c==34{out.extend(std::iter::repeat(92).take(slashes*2+1));out.push(34);slashes=0;}else{out.extend(std::iter::repeat(92).take(slashes));slashes=0;out.push(c);}}
    out.extend(std::iter::repeat(92).take(slashes*2));out.push(34);
}

#[cfg(test)]
mod tests{
    use super::*;
    #[cfg(target_os="linux")]
    #[test]
    fn process_group_termination_kills_worker_descendants(){
        use std::ffi::OsString;use std::thread;use std::time::{Duration,Instant};
        let file=std::env::temp_dir().join(format!("avic-supervisor-grandchild-{}-{}.pid",std::process::id(),std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos()));
        let script=format!("sleep 60 & echo $! > '{}' ; wait",file.display());
        let(mut child,containment)=WorkerProcess::spawn(Path::new("/bin/sh"),&[OsString::from("-c"),OsString::from(script)]).unwrap();
        let deadline=Instant::now()+Duration::from_secs(3);while !file.exists(){assert!(Instant::now()<deadline);thread::sleep(Duration::from_millis(10));}
        let pid:i32=std::fs::read_to_string(&file).unwrap().trim().parse().unwrap();
        containment.terminate(&mut child).unwrap();drop(containment);let _=child.wait();
        let deadline=Instant::now()+Duration::from_secs(3);loop{let stat=std::fs::read_to_string(format!("/proc/{pid}/stat"));let done=match stat{Err(e)if e.kind()==io::ErrorKind::NotFound=>true,Ok(s)=>s.split_whitespace().nth(2)==Some("Z"),Err(_)=>false};if done{break;}assert!(Instant::now()<deadline,"grandchild survived");thread::sleep(Duration::from_millis(20));}
        let _=std::fs::remove_file(file);
    }
    #[cfg(windows)]
    #[test]
    fn windows_worker_is_job_assigned_before_execution_and_killed_on_close(){
        use std::ffi::OsString;let exe=Path::new(r"C:WindowsSystem32WindowsPowerShell1.0powershell.exe");
        let(mut child,containment)=WorkerProcess::spawn(exe,&[OsString::from("-NoProfile"),OsString::from("-Command"),OsString::from("while ($true) { [System.Threading.Thread]::Sleep(1000) }")]).unwrap();
        assert!(child.try_wait().unwrap().is_none());drop(containment);
        let deadline=std::time::Instant::now()+std::time::Duration::from_secs(5);loop{if child.try_wait().unwrap().is_some(){break;}assert!(std::time::Instant::now()<deadline,"Worker survived Job close");std::thread::sleep(std::time::Duration::from_millis(20));}
    }
    #[test]
    fn executable_verification_accepts_matching_digest_and_canonicalizes_path(){let exe=std::env::current_exe().unwrap();let digest=sha256_file(&exe).unwrap();let verified=VerifiedExecutable::verify(&exe,&digest).unwrap();assert!(verified.path().is_absolute());assert!(verified.path().is_file());}
    #[test]
    fn executable_verification_rejects_mismatch_and_malformed_digest(){let exe=std::env::current_exe().unwrap();assert_eq!(VerifiedExecutable::verify(&exe,&"0".repeat(64)).unwrap_err().kind(),io::ErrorKind::PermissionDenied);assert_eq!(VerifiedExecutable::verify(&exe,"not-a-sha256").unwrap_err().kind(),io::ErrorKind::InvalidInput);}
}
