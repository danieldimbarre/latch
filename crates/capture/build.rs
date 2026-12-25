//! Compiles the shaders. The program then needs no compiler when it runs.

use std::{
    env,
    ffi::{CStr, c_char, c_void},
    fs,
    path::Path,
    ptr, slice,
};

#[link(name = "d3dcompiler_47", kind = "raw-dylib")]
unsafe extern "system" {
    fn D3DCompile(
        source: *const c_void,
        size: usize,
        name: *const c_char,
        defines: *const c_void,
        include: *const c_void,
        entry: *const c_char,
        target: *const c_char,
        flags: u32,
        effect_flags: u32,
        code: *mut *mut Blob,
        messages: *mut *mut Blob,
    ) -> i32;
}

const OPTIMISE: u32 = 1 << 15;

/// An `ID3DBlob`.
#[repr(C)]
struct Blob {
    methods: *const Methods,
}

#[repr(C)]
struct Methods {
    unknown: [usize; 3],
    data: unsafe extern "system" fn(*mut Blob) -> *const u8,
    size: unsafe extern "system" fn(*mut Blob) -> usize,
}

/// The contents of a blob, which is never freed.
unsafe fn contents(blob: *mut Blob) -> &'static [u8] {
    if blob.is_null() {
        return &[];
    }
    let methods = &*(*blob).methods;
    slice::from_raw_parts((methods.data)(blob), (methods.size)(blob))
}

fn compile(source: &str, entry: &CStr, target: &CStr) -> &'static [u8] {
    let (mut code, mut messages) = (ptr::null_mut(), ptr::null_mut());
    // SAFETY: the source and both names outlive the call.
    unsafe {
        let status = D3DCompile(
            source.as_ptr().cast(),
            source.len(),
            ptr::null(),
            ptr::null(),
            ptr::null(),
            entry.as_ptr(),
            target.as_ptr(),
            OPTIMISE,
            0,
            &mut code,
            &mut messages,
        );
        assert!(status >= 0, "{}", String::from_utf8_lossy(contents(messages)));
        contents(code)
    }
}

fn main() {
    println!("cargo::rerun-if-changed=src/cursor.hlsl");
    let source = fs::read_to_string("src/cursor.hlsl").unwrap();
    let folder = env::var("OUT_DIR").unwrap();
    for (entry, target) in [(c"vertex", c"vs_5_0"), (c"pixel", c"ps_5_0")] {
        let file = Path::new(&folder).join(entry.to_str().unwrap()).with_extension("cso");
        fs::write(file, compile(&source, entry, target)).unwrap();
    }
}
