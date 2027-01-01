//! windows-core 0.62 (through wgpu-hal/gpu-allocator) links a few COM
//! task-memory allocator functions from combase.dll. combase.dll is not a
//! Windows 8 feature - it is simply where Microsoft moved the allocator
//! exports in Windows 8. On Windows 7 the same functions live in their
//! original home, ole32.dll, which is what every native Windows 7
//! application links against. There is no feature difference either way.
//!
//! Because combase.dll does not exist as a file on Windows 7, a static
//! import would stop the exe from loading at all. The win7 target's
//! rustflags therefore mark combase.dll as delay-loaded, deferring
//! resolution to the first actual call; when the load fails there, the
//! delay-load helper (delayimp.lib) consults `__pfnDliFailureHook2`, and
//! this hook returns ole32.dll - resolving the call to the function's
//! canonical Windows 7 implementation. On Windows 8+ combase.dll loads
//! normally and the hook never runs.
//!
//! In practice the call is not even expected to happen on Windows 7: the
//! imports ride along in DXGI/D3D12-centric windows-core code paths that
//! are unreachable there (wgpu probes DX12 dynamically and it does not
//! exist). Compiling the import out entirely is not possible without
//! forking windows-rs, which offers no ole32 targeting option - and the
//! release pipeline's import gate additionally restricts combase symbols
//! to the subset ole32 exports, so any future windows-core update reaching
//! for a genuinely post-Windows-7 API fails the build instead of shipping.

use std::ffi::c_void;
use windows::core::w;
use windows::Win32::System::LibraryLoader::LoadLibraryW;
use windows::Win32::System::WindowsProgramming::DELAYLOAD_INFO;

/// `dliFailLoadLib` from delayimp.h: the helper could not load the DLL.
const DLI_FAIL_LOAD_LIB: u32 = 3;

/// delayimp.lib reads this symbol; defining it replaces the library's
/// default (no hook).
#[unsafe(no_mangle)]
#[used]
#[allow(non_upper_case_globals)]
static __pfnDliFailureHook2: unsafe extern "system" fn(u32, *const DELAYLOAD_INFO) -> *const c_void =
    failure_hook;

/// Called from the binary's startup code: rlib members are pulled into the
/// final link only when referenced, and this reference is what carries the
/// hook object into the executable.
pub fn ensure_failure_hook_linked() {
    std::hint::black_box(&__pfnDliFailureHook2);
}

unsafe extern "system" fn failure_hook(notify: u32, info: *const DELAYLOAD_INFO) -> *const c_void {
    if notify == DLI_FAIL_LOAD_LIB
        && (*info)
            .TargetDllName
            .as_bytes()
            .eq_ignore_ascii_case(b"combase.dll")
    {
        if let Ok(ole32) = LoadLibraryW(w!("ole32.dll")) {
            return ole32.0 as *const c_void;
        }
    }
    std::ptr::null()
}
