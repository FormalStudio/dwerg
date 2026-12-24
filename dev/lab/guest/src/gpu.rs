//! Reads a buffer that is on screen through the GPU that drew it.
//!
//! Such a buffer is tiled and may be compressed or lie in video memory, so the processor cannot make
//! sense of it. The GPU picks the wanted pixels into a small picture, and only that travels.

use std::ffi::{CStr, CString, c_char, c_int, c_uint, c_void};
use std::io;
use std::path::Path;
use std::ptr::null;

type Ptr = *mut c_void;

macro_rules! functions {
    ($($name:ident: fn($($arg:ty),*) $(-> $ret:ty)?;)*) => {
        #[allow(non_snake_case)]
        struct Api { $($name: unsafe extern "C" fn($($arg),*) $(-> $ret)?,)* }
        impl Api {
            fn load() -> io::Result<Self> {
                // SAFETY: both libraries only set themselves up when loaded.
                let (egl, gl) = unsafe {
                    (libc::dlopen(c"libEGL.so.1".as_ptr(), libc::RTLD_NOW), libc::dlopen(c"libGLESv2.so.2".as_ptr(), libc::RTLD_NOW))
                };
                if egl.is_null() || gl.is_null() {
                    return Err(io::Error::other("libEGL or libGLESv2 is missing"));
                }
                // SAFETY: eglGetProcAddress has this signature.
                let extra: unsafe extern "C" fn(*const c_char) -> Ptr = unsafe {
                    std::mem::transmute(libc::dlsym(egl, c"eglGetProcAddress".as_ptr()))
                };
                Ok(Self { $($name: {
                    let name = CString::new(stringify!($name)).unwrap();
                    // SAFETY: each signature below is the one of its specification.
                    unsafe {
                        let p = [libc::dlsym(egl, name.as_ptr()), libc::dlsym(gl, name.as_ptr()), extra(name.as_ptr())]
                            .into_iter().find(|p| !p.is_null())
                            .ok_or_else(|| io::Error::other(concat!(stringify!($name), " is missing")))?;
                        std::mem::transmute::<Ptr, unsafe extern "C" fn($($arg),*) $(-> $ret)?>(p)
                    }
                },)* })
            }
        }
    };
}

functions! {
    eglQueryDevicesEXT: fn(c_int, *mut Ptr, *mut c_int) -> c_uint;
    eglQueryDeviceStringEXT: fn(Ptr, c_int) -> *const c_char;
    eglGetPlatformDisplayEXT: fn(c_uint, Ptr, *const c_int) -> Ptr;
    eglInitialize: fn(Ptr, *mut c_int, *mut c_int) -> c_uint;
    eglBindAPI: fn(c_uint) -> c_uint;
    eglCreateContext: fn(Ptr, Ptr, Ptr, *const c_int) -> Ptr;
    eglMakeCurrent: fn(Ptr, Ptr, Ptr, Ptr) -> c_uint;
    eglGetError: fn() -> c_int;
    eglCreateImageKHR: fn(Ptr, Ptr, c_uint, Ptr, *const c_int) -> Ptr;
    eglDestroyImageKHR: fn(Ptr, Ptr) -> c_uint;
    glEGLImageTargetTexture2DOES: fn(c_uint, Ptr);
    glCreateShader: fn(c_uint) -> c_uint;
    glShaderSource: fn(c_uint, c_int, *const *const c_char, *const c_int);
    glCompileShader: fn(c_uint);
    glCreateProgram: fn() -> c_uint;
    glAttachShader: fn(c_uint, c_uint);
    glLinkProgram: fn(c_uint);
    glGetProgramiv: fn(c_uint, c_uint, *mut c_int);
    glUseProgram: fn(c_uint);
    glGetUniformLocation: fn(c_uint, *const c_char) -> c_int;
    glUniform2i: fn(c_int, c_int, c_int);
    glGenVertexArrays: fn(c_int, *mut c_uint);
    glBindVertexArray: fn(c_uint);
    glGenTextures: fn(c_int, *mut c_uint);
    glDeleteTextures: fn(c_int, *const c_uint);
    glBindTexture: fn(c_uint, c_uint);
    glTexStorage2D: fn(c_uint, c_int, c_uint, c_int, c_int);
    glGenFramebuffers: fn(c_int, *mut c_uint);
    glBindFramebuffer: fn(c_uint, c_uint);
    glFramebufferTexture2D: fn(c_uint, c_uint, c_uint, c_uint, c_int);
    glViewport: fn(c_int, c_int, c_int, c_int);
    glDrawArrays: fn(c_uint, c_int, c_int);
    glReadPixels: fn(c_int, c_int, c_int, c_int, c_uint, c_uint, *mut c_void);
    glGetError: fn() -> c_uint;
}

const TEXTURE_2D: c_uint = 0x0de1;
const TEXTURE_EXTERNAL: c_uint = 0x8d65;
const FRAMEBUFFER: c_uint = 0x8d40;
const RGBA8: c_uint = 0x8058;

const VERTEX: &CStr = c"#version 300 es
void main() { gl_Position = vec4(vec2(gl_VertexID & 1, gl_VertexID >> 1) * 4.0 - 1.0, 0.0, 1.0); }";
const FRAGMENT: &CStr = c"#version 300 es
#extension GL_OES_EGL_image_external_essl3 : require
precision highp float;
uniform highp samplerExternalOES screen;
uniform ivec2 step_;
out vec4 color;
void main() { color = vec4(texelFetch(screen, ivec2(gl_FragCoord.xy) * step_, 0).rgb, 1.0); }";

pub struct Plane {
    pub fd: i32,
    pub offset: u32,
    pub pitch: u32,
}

/// A buffer as the kernel describes it.
pub struct Buffer {
    pub width: u32,
    pub height: u32,
    pub format: u32,
    pub modifier: Option<u64>,
    pub planes: Vec<Plane>,
}

pub struct Gpu {
    api: Api,
    display: Ptr,
    context: Ptr,
    step: c_int,
}

fn check(ok: bool, what: &str, api: &Api) -> io::Result<()> {
    // SAFETY: takes nothing and returns the thread's last error.
    if ok { Ok(()) } else { Err(io::Error::other(format!("{what}: EGL error {:#x}", unsafe { (api.eglGetError)() }))) }
}

impl Gpu {
    /// A context on the GPU behind `card`. It belongs to the thread that calls this.
    pub fn open(card: &Path) -> io::Result<Self> {
        let api = Api::load()?;
        // SAFETY: plain EGL and GLES set-up, every pointer is to a live local.
        unsafe {
            let (mut devices, mut count) = ([std::ptr::null_mut(); 16], 0);
            (api.eglQueryDevicesEXT)(16, devices.as_mut_ptr(), &mut count);
            let device = devices[..count as usize].iter().copied().find(|d| {
                let file = (api.eglQueryDeviceStringEXT)(*d, 0x3233);
                !file.is_null() && CStr::from_ptr(file).to_str().is_ok_and(|f| Path::new(f) == card)
            });
            let device = device.ok_or_else(|| io::Error::other(format!("no EGL device for {}", card.display())))?;
            let display = (api.eglGetPlatformDisplayEXT)(0x313f, device, null());
            check(
                (api.eglInitialize)(display, std::ptr::null_mut(), std::ptr::null_mut()) != 0,
                "eglInitialize",
                &api,
            )?;
            (api.eglBindAPI)(0x30a0);
            let none = std::ptr::null_mut();
            let context = (api.eglCreateContext)(display, none, none, [0x3098, 3, 0x3038].as_ptr());
            check(!context.is_null(), "eglCreateContext", &api)?;
            check((api.eglMakeCurrent)(display, none, none, context) != 0, "eglMakeCurrent", &api)?;

            let program = (api.glCreateProgram)();
            for (kind, source) in [(0x8b31, VERTEX), (0x8b30, FRAGMENT)] {
                let shader = (api.glCreateShader)(kind);
                (api.glShaderSource)(shader, 1, &source.as_ptr(), null());
                (api.glCompileShader)(shader);
                (api.glAttachShader)(program, shader);
            }
            (api.glLinkProgram)(program);
            let mut linked = 0;
            (api.glGetProgramiv)(program, 0x8b82, &mut linked);
            if linked == 0 {
                return Err(io::Error::other("the GPU refuses the reading shader"));
            }
            (api.glUseProgram)(program);
            let (mut array, mut target) = (0, 0);
            (api.glGenVertexArrays)(1, &mut array);
            (api.glBindVertexArray)(array);
            (api.glGenFramebuffers)(1, &mut target);
            (api.glBindFramebuffer)(FRAMEBUFFER, target);
            let step = (api.glGetUniformLocation)(program, c"step_".as_ptr());
            Ok(Self { api, display, context, step })
        }
    }

    /// One pixel in `step` each way, top row first, as R, G, B, A bytes.
    pub fn read(&self, b: &Buffer, step: (usize, usize)) -> io::Result<Vec<u32>> {
        const PLANES: [[c_int; 5]; 4] = [
            [0x3272, 0x3273, 0x3274, 0x3443, 0x3444],
            [0x3275, 0x3276, 0x3277, 0x3445, 0x3446],
            [0x3278, 0x3279, 0x327a, 0x3447, 0x3448],
            [0x3440, 0x3441, 0x3442, 0x3449, 0x344a],
        ];
        let mut list = vec![0x3057, b.width as c_int, 0x3056, b.height as c_int, 0x3271, b.format as c_int];
        for (p, names) in b.planes.iter().zip(PLANES) {
            list.extend([names[0], p.fd, names[1], p.offset as c_int, names[2], p.pitch as c_int]);
            if let Some(m) = b.modifier {
                list.extend([names[3], m as u32 as c_int, names[4], (m >> 32) as c_int]);
            }
        }
        list.push(0x3038);
        let (w, h) = (b.width as usize / step.0, (b.height as usize).div_ceil(step.1));
        let mut out = vec![0u32; w * h];
        let a = &self.api;
        // SAFETY: the context is this thread's, and `out` holds the w * h pixels of four bytes asked for.
        unsafe {
            let none = std::ptr::null_mut();
            check((a.eglMakeCurrent)(self.display, none, none, self.context) != 0, "eglMakeCurrent", a)?;
            let image = (a.eglCreateImageKHR)(self.display, none, 0x3270, none, list.as_ptr());
            check(!image.is_null(), "the GPU cannot open the screen's buffer", a)?;
            let mut textures = [0; 2];
            (a.glGenTextures)(2, textures.as_mut_ptr());
            (a.glBindTexture)(TEXTURE_2D, textures[0]);
            (a.glTexStorage2D)(TEXTURE_2D, 1, RGBA8, w as c_int, h as c_int);
            (a.glFramebufferTexture2D)(FRAMEBUFFER, 0x8ce0, TEXTURE_2D, textures[0], 0);
            (a.glBindTexture)(TEXTURE_EXTERNAL, textures[1]);
            (a.glEGLImageTargetTexture2DOES)(TEXTURE_EXTERNAL, image);
            (a.glUniform2i)(self.step, step.0 as c_int, step.1 as c_int);
            (a.glViewport)(0, 0, w as c_int, h as c_int);
            (a.glDrawArrays)(4, 0, 3);
            (a.glReadPixels)(0, 0, w as c_int, h as c_int, 0x1908, 0x1401, out.as_mut_ptr().cast());
            let error = (a.glGetError)();
            (a.glDeleteTextures)(2, textures.as_ptr());
            (a.eglDestroyImageKHR)(self.display, image);
            if error != 0 {
                return Err(io::Error::other(format!("reading the screen: GL error {error:#x}")));
            }
        }
        Ok(out)
    }
}
