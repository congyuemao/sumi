//! A protected DACL containing only the process user's SID. No discovery
//! file or token is needed, and remote named-pipe clients are rejected.

use std::{
    ffi::c_void,
    io,
    pin::Pin,
    ptr,
    sync::Arc,
    task::{Context, Poll, ready},
};
use tokio::net::windows::named_pipe::{
    ClientOptions, NamedPipeClient, NamedPipeServer, ServerOptions,
};
use windows_sys::Win32::{
    Foundation::{CloseHandle, LocalFree},
    Security::{
        Authorization::{
            ConvertSidToStringSidW, ConvertStringSecurityDescriptorToSecurityDescriptorW,
        },
        GetTokenInformation, SECURITY_ATTRIBUTES, TOKEN_QUERY, TOKEN_USER, TokenUser,
    },
    System::Threading::{GetCurrentProcess, OpenProcessToken},
};

fn user_sid() -> io::Result<String> {
    // SAFETY: token is initialised by OpenProcessToken; aligned storage is
    // sized by GetTokenInformation and remains alive while its SID is used.
    unsafe {
        let mut token = ptr::null_mut();
        if OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token) == 0 {
            return Err(io::Error::last_os_error());
        }
        let mut len = 0;
        GetTokenInformation(token, TokenUser, ptr::null_mut(), 0, &mut len);
        let mut data = vec![0usize; (len as usize).div_ceil(size_of::<usize>())];
        let ok = GetTokenInformation(token, TokenUser, data.as_mut_ptr().cast(), len, &mut len);
        let error = io::Error::last_os_error();
        CloseHandle(token);
        if ok == 0 {
            return Err(error);
        }
        let user = &*data.as_ptr().cast::<TOKEN_USER>();
        let mut sid = ptr::null_mut();
        if ConvertSidToStringSidW(user.User.Sid, &mut sid) == 0 {
            return Err(io::Error::last_os_error());
        }
        let mut n = 0;
        while *sid.add(n) != 0 {
            n += 1;
        }
        let result = String::from_utf16_lossy(std::slice::from_raw_parts(sid, n));
        LocalFree(sid.cast());
        Ok(result)
    }
}

pub(super) fn endpoint(namespace: Option<&str>) -> io::Result<String> {
    let suffix = namespace.unwrap_or("live");
    if !suffix
        .bytes()
        .all(|c| c.is_ascii_alphanumeric() || c == b'-')
    {
        return Err(io::Error::other("invalid pipe namespace"));
    }
    Ok(format!(r"\\.\pipe\sumi-mcp-{}-{suffix}", user_sid()?))
}

/// All instances are in use (`ERROR_PIPE_BUSY`), from either end.
pub(super) fn busy(e: &io::Error) -> bool {
    e.raw_os_error() == Some(231)
}

/// `first` creates the endpoint and fails if any process already owns it.
pub(super) fn listen(endpoint: &str, first: bool) -> io::Result<NamedPipeServer> {
    let sddl: Vec<u16> = format!("D:P(A;;GA;;;{})\0", user_sid()?)
        .encode_utf16()
        .collect();
    // SAFETY: Windows allocates the descriptor, used synchronously by
    // CreateNamedPipe through Tokio, then freed with LocalFree.
    unsafe {
        let mut descriptor = ptr::null_mut();
        if ConvertStringSecurityDescriptorToSecurityDescriptorW(
            sddl.as_ptr(),
            1,
            &mut descriptor,
            ptr::null_mut(),
        ) == 0
        {
            return Err(io::Error::last_os_error());
        }
        let mut attrs = SECURITY_ATTRIBUTES {
            nLength: size_of::<SECURITY_ATTRIBUTES>() as u32,
            lpSecurityDescriptor: descriptor,
            bInheritHandle: 0,
        };
        let result = ServerOptions::new()
            .first_pipe_instance(first)
            .max_instances(super::MAX_CLIENTS)
            .reject_remote_clients(true)
            .create_with_security_attributes_raw(
                endpoint,
                (&mut attrs as *mut SECURITY_ATTRIBUTES).cast::<c_void>(),
            );
        LocalFree(descriptor);
        result
    }
}

pub(super) struct PipeIo(pub Arc<NamedPipeServer>);

impl tokio::io::AsyncRead for PipeIo {
    fn poll_read(
        self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &mut tokio::io::ReadBuf<'_>,
    ) -> Poll<io::Result<()>> {
        if buf.remaining() == 0 {
            return Poll::Ready(Ok(()));
        }
        loop {
            ready!(self.0.poll_read_ready(cx))?;
            match self.0.try_read(buf.initialize_unfilled()) {
                Ok(n) => {
                    buf.advance(n);
                    return Poll::Ready(Ok(()));
                }
                Err(e) if e.kind() == io::ErrorKind::WouldBlock => {}
                Err(e) => return Poll::Ready(Err(e)),
            }
        }
    }
}

impl tokio::io::AsyncWrite for PipeIo {
    fn poll_write(
        self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &[u8],
    ) -> Poll<io::Result<usize>> {
        loop {
            ready!(self.0.poll_write_ready(cx))?;
            match self.0.try_write(buf) {
                Err(e) if e.kind() == io::ErrorKind::WouldBlock => {}
                result => return Poll::Ready(result),
            }
        }
    }
    fn poll_flush(self: Pin<&mut Self>, _: &mut Context<'_>) -> Poll<io::Result<()>> {
        Poll::Ready(Ok(()))
    }
    fn poll_shutdown(self: Pin<&mut Self>, _: &mut Context<'_>) -> Poll<io::Result<()>> {
        Poll::Ready(Ok(()))
    }
}

/// Retries briefly while the window opens the next instance after another
/// client connected; a full window stays busy and fails.
pub async fn connect_waiting(namespace: Option<&str>) -> io::Result<NamedPipeClient> {
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(2);
    loop {
        match connect(namespace) {
            Err(e) if busy(&e) && std::time::Instant::now() < deadline => {
                tokio::time::sleep(std::time::Duration::from_millis(50)).await;
            }
            result => return result,
        }
    }
}

pub fn connect(namespace: Option<&str>) -> io::Result<NamedPipeClient> {
    // Identification prevents a same-user pipe squatter from impersonating
    // a more privileged client that happens to attach to it.
    ClientOptions::new()
        .security_qos_flags(0x0001_0000)
        .open(endpoint(namespace)?)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::windows::io::AsRawHandle;
    use windows_sys::Win32::Security::{
        ACCESS_ALLOWED_ACE,
        Authorization::{ConvertStringSidToSidW, GetSecurityInfo, SE_KERNEL_OBJECT},
        DACL_SECURITY_INFORMATION, EqualSid, GetAce, GetSecurityDescriptorControl,
        SE_DACL_PROTECTED,
    };

    #[tokio::test]
    async fn pipe_acl_grants_only_current_user() {
        let endpoint = endpoint(Some(&format!("acl-test-{}", std::process::id()))).unwrap();
        let pipe = listen(&endpoint, true).unwrap();
        // SAFETY: GetSecurityInfo allocates descriptor; its ACL/ACE pointers
        // stay valid until LocalFree. Both SID allocations are freed below.
        unsafe {
            let mut dacl = ptr::null_mut();
            let mut descriptor = ptr::null_mut();
            assert_eq!(
                GetSecurityInfo(
                    pipe.as_raw_handle(),
                    SE_KERNEL_OBJECT,
                    DACL_SECURITY_INFORMATION,
                    ptr::null_mut(),
                    ptr::null_mut(),
                    &mut dacl,
                    ptr::null_mut(),
                    &mut descriptor
                ),
                0
            );
            assert!(!dacl.is_null());
            assert_eq!((*dacl).AceCount, 1);
            let (mut control, mut revision) = (0, 0);
            assert_ne!(
                GetSecurityDescriptorControl(descriptor, &mut control, &mut revision),
                0
            );
            assert_ne!(control & SE_DACL_PROTECTED, 0);
            let mut ace = ptr::null_mut();
            assert_ne!(GetAce(dacl, 0, &mut ace), 0);
            let ace = &*ace.cast::<ACCESS_ALLOWED_ACE>();
            assert_eq!(ace.Header.AceType, 0); // ACCESS_ALLOWED_ACE_TYPE
            let sid: Vec<u16> = format!("{}\0", user_sid().unwrap())
                .encode_utf16()
                .collect();
            let mut expected = ptr::null_mut();
            assert_ne!(ConvertStringSidToSidW(sid.as_ptr(), &mut expected), 0);
            assert_ne!(
                EqualSid((&ace.SidStart as *const u32).cast_mut().cast(), expected),
                0
            );
            LocalFree(expected);
            LocalFree(descriptor);
        }
    }
}
