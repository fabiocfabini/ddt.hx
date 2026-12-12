//! ddt native module: a PTY plus a VT100 screen that a Steel component
//! draws inside Helix. Exposed to Scheme as `ddt/native` via
//! `#%require-dylib "libddt_native"`.

use steel::steel_vm::ffi::FFIModule;

pub mod keys;
pub mod mouse;

steel::declare_module!(create_module);

fn create_module() -> FFIModule {
    FFIModule::new("ddt/native")
}
