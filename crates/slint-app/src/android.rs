//! Keep JNI work out of Slint bindings. The queue and its runtime belong to the process.
//! Windows come and go, and each new one continues on the same queue.
use crate::background::{Background, Status, System};
use crate::{links, platform, App, Session};
use bododownload_engine::{Conditions, DownloadState, Engine, Publisher};
use jni::{
    objects::{GlobalRef, JClass, JObject, JString},
    JNIEnv, JavaVM,
};
use slint::android::android_activity::{MainEvent, PollEvent};
use slint::ComponentHandle;
use std::{
    cell::{Cell, RefCell},
    sync::{Arc, Mutex, MutexGuard, OnceLock, PoisonError},
};

/// A Java object that any thread can call.
struct Object {
    vm: JavaVM,
    object: GlobalRef,
}

/// The one queue of this process. It outlives every window, so a second engine never opens the
/// same files.
struct Process {
    background: Background,
    host: Arc<Object>,
}
static PROCESS: Mutex<Option<Process>> = Mutex::new(None);

fn process() -> MutexGuard<'static, Option<Process>> {
    PROCESS.lock().unwrap_or_else(PoisonError::into_inner)
}

thread_local! {
    static WINDOW:RefCell<Option<slint::Weak<App>>>=const{RefCell::new(None)};
    static ACTIVITY:RefCell<Option<Arc<Object>>>=const{RefCell::new(None)};
    static ATTACHED:Cell<bool>=const{Cell::new(false)};
}
impl Object {
    fn activity() -> Result<Self, Box<dyn std::error::Error>> {
        platform::ANDROID.with(|slot| {
            let app = slot.borrow();
            let app = app.as_ref().ok_or("Android activity unavailable")?;
            // Both pointers are supplied by android-activity. Keep a separate
            // global reference for tasks that can outlive a single JNI call.
            let vm = unsafe { JavaVM::from_raw(app.vm_as_ptr().cast()) }?;
            let obj = unsafe { JObject::from_raw(app.activity_as_ptr().cast()) };
            let object = vm.attach_current_thread()?.new_global_ref(&obj)?;
            Ok(Self { vm, object })
        })
    }
    /// The part of the Java code that needs no activity.
    fn host() -> Result<Self, Box<dyn std::error::Error>> {
        const SIGNATURE: &str = "()Lcom/bododownload/client/slint/TransferHost;";
        let activity = Self::activity()?;
        let object = activity.call(|env, obj| {
            let host = env.call_method(obj, "transferHost", SIGNATURE, &[])?.l()?;
            env.new_global_ref(host)
        })?;
        Ok(Self {
            vm: activity.vm,
            object,
        })
    }
    fn dispatch(&self, cmd: &str, value: &str) {
        let Ok(mut env) = self.vm.attach_current_thread() else {
            return;
        };
        let result = env.with_local_frame(6, |env| -> jni::errors::Result<()> {
            let c = env.new_string(cmd)?;
            let v = env.new_string(value)?;
            env.call_method(
                &self.object,
                "dispatch",
                "(Ljava/lang/String;Ljava/lang/String;)V",
                &[(&c).into(), (&v).into()],
            )?;
            Ok(())
        });
        if result.is_err() {
            let _ = env.exception_clear();
        }
    }
}

impl Object {
    fn call<T>(
        &self,
        f: impl FnOnce(&mut JNIEnv, &JObject) -> jni::errors::Result<T>,
    ) -> jni::errors::Result<T> {
        let mut env = self.vm.attach_current_thread()?;
        let result = env.with_local_frame(10, |env| f(env, self.object.as_obj()));
        if result.is_err() {
            let _ = env.exception_clear();
        }
        result
    }

    fn storage<T>(
        &self,
        f: impl FnOnce(&mut JNIEnv, &JObject) -> jni::errors::Result<T>,
    ) -> std::io::Result<T> {
        self.call(f).map_err(|_| {
            std::io::Error::other(
                "Could not access Downloads. Check storage space and access, then retry.",
            )
        })
    }

    fn read_conditions(&self) -> i32 {
        self.call(|env, obj| env.call_method(obj, "transferConditions", "()I", &[])?.i())
            .unwrap_or_default()
    }
}

impl System for Object {
    fn conditions(&self) -> Conditions {
        crate::conditions::observe(|| crate::conditions::decode(self.read_conditions()))
    }

    fn show(&self, status: Status) {
        let (active, waiting) = (status != Status::Idle, status == Status::Waiting);
        let _ = self.call(|env, obj| {
            env.call_method(obj, "show", "(ZZ)V", &[active.into(), waiting.into()])?;
            Ok(())
        });
    }

    fn finished(&self, title: &str, file_name: &str) {
        const SIGNATURE: &str = "(Ljava/lang/String;Ljava/lang/String;)V";
        let _ = self.call(|env, obj| {
            let title = env.new_string(title)?;
            let name = env.new_string(file_name)?;
            env.call_method(
                obj,
                "finished",
                SIGNATURE,
                &[(&title).into(), (&name).into()],
            )?;
            Ok(())
        });
    }
}

/// The runtime of the process. Transfers and their connections run on it, so it never stops.
pub(crate) fn runtime() -> std::io::Result<&'static tokio::runtime::Runtime> {
    static RUNTIME: OnceLock<tokio::runtime::Runtime> = OnceLock::new();
    if let Some(runtime) = RUNTIME.get() {
        return Ok(runtime);
    }
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()?;
    Ok(RUNTIME.get_or_init(|| runtime))
}

pub(crate) fn has_queue() -> bool {
    process().is_some()
}

/// Continue on the queue of this process, or open it for the first window.
pub(crate) fn engine(
    open: impl FnOnce(Arc<dyn Publisher>) -> bododownload_engine::Result<Engine>,
) -> Result<Engine, Box<dyn std::error::Error>> {
    let mut slot = process();
    let engine = if let Some(process) = slot.as_ref() {
        process.background.attach()
    } else {
        let host = Arc::new(Object::host()?);
        let engine = open(host.clone())?;
        let background = Background::start(engine.clone(), host.clone());
        *slot = Some(Process { background, host });
        engine
    };
    ATTACHED.set(true);
    Ok(engine)
}

/// Tell the supervisor that the queue may have changed.
pub(crate) fn refresh() {
    if let Some(process) = process().as_ref() {
        process.background.refresh();
    }
}

pub(crate) fn condition_reader() -> impl Fn() -> i32 + Send + Sync {
    let host = process().as_ref().map(|process| process.host.clone());
    move || host.as_ref().map_or(0, |host| host.read_conditions())
}

impl Publisher for Object {
    fn publish(
        &self,
        download: &bododownload_engine::Download,
        stage: &std::path::Path,
    ) -> std::io::Result<String> {
        const SIGNATURE: &str = concat!(
            "(Ljava/lang/String;Ljava/lang/String;",
            "Ljava/lang/String;Ljava/lang/String;)Ljava/lang/String;"
        );
        let folder = std::path::Path::new(&download.directory)
            .file_name()
            .and_then(|s| s.to_str())
            .ok_or_else(|| std::io::Error::other("Missing download category"))?;
        self.storage(|env, obj| {
            let id = env.new_string(&download.id)?;
            let source = env.new_string(stage.to_string_lossy())?;
            let name = env.new_string(&download.file_name)?;
            let folder = env.new_string(folder)?;
            let result = env
                .call_method(
                    obj,
                    "publishDownload",
                    SIGNATURE,
                    &[
                        (&id).into(),
                        (&source).into(),
                        (&name).into(),
                        (&folder).into(),
                    ],
                )?
                .l()?;
            let actual = JString::from(result);
            let text = String::from(env.get_string(&actual)?);
            Ok(text)
        })
    }

    fn open(&self, id: &str) -> std::io::Result<std::fs::File> {
        use std::os::fd::FromRawFd;
        let fd = self.storage(|env, obj| {
            let key = env.new_string(id)?;
            env.call_method(
                obj,
                "downloadDescriptor",
                "(Ljava/lang/String;)I",
                &[(&key).into()],
            )?
            .i()
        })?;
        if fd < 0 {
            return Err(std::io::ErrorKind::NotFound.into());
        }
        // detachFd transfers sole ownership of the descriptor to this File.
        Ok(unsafe { std::fs::File::from_raw_fd(fd) })
    }
}

fn private_file(download: &bododownload_engine::Download) -> bool {
    std::path::Path::new(&download.directory).ends_with("downloads")
}

pub(crate) fn open_file(
    engine: &Engine,
    download: &bododownload_engine::Download,
) -> Result<(), Box<dyn std::error::Error>> {
    let legacy = private_file(download);
    if legacy {
        engine
            .completed_file(&download.id)
            .map_err(|_| "The file was moved, changed or deleted.")?;
    }
    Object::activity()?.storage(|env, obj| {
        let id = env.new_string(&download.id)?;
        let name = env.new_string(&download.file_name)?;
        env.call_method(
            obj,
            "openDownload",
            "(Ljava/lang/String;Ljava/lang/String;Z)V",
            &[(&id).into(), (&name).into(), legacy.into()],
        )?;
        Ok(())
    })?;
    Ok(())
}

pub(crate) fn remove(engine: &Engine, id: &str, delete: bool) -> bododownload_engine::Result<()> {
    let download = engine.download(id)?;
    let host = process().as_ref().map(|process| process.host.clone());
    if download.state != DownloadState::Completed || private_file(&download) {
        if delete {
            engine.trash(id, platform::trash)?;
        } else {
            engine.remove(id)?;
        }
        // The app may have closed while it saved the copy in Downloads.
        if let Some(host) = &host {
            let _ = host.storage(|env, obj| {
                let id = env.new_string(id)?;
                env.call_method(
                    obj,
                    "discardDownload",
                    "(Ljava/lang/String;)V",
                    &[(&id).into()],
                )?;
                Ok(())
            });
        }
        return Ok(());
    }
    let host = host.ok_or_else(|| std::io::Error::other("Downloads unavailable"))?;
    let remove = |delete: bool| {
        host.storage(|env, obj| {
            let id = env.new_string(id)?;
            let name = env.new_string(&download.file_name)?;
            env.call_method(
                obj,
                "removeDownload",
                "(Ljava/lang/String;Ljava/lang/String;JZ)V",
                &[
                    (&id).into(),
                    (&name).into(),
                    (download.bytes_written as i64).into(),
                    delete.into(),
                ],
            )?;
            Ok(())
        })
    };
    if delete {
        remove(true)?;
    }
    engine.remove(id)?;
    remove(false)?;
    Ok(())
}

pub(crate) fn icon_resolver() -> impl Fn(&str) -> Option<image::RgbaImage> {
    let activity = ACTIVITY.with(|slot| slot.borrow().clone());
    move |extension| {
        let activity = activity.as_ref()?;
        let mut env = activity.vm.attach_current_thread().ok()?;
        let result = env.with_local_frame(4, |env| -> jni::errors::Result<Option<Vec<u8>>> {
            let ext = env.new_string(extension)?;
            let icon = env
                .call_method(
                    &activity.object,
                    "handlerIcon",
                    "(Ljava/lang/String;I)[B",
                    &[(&ext).into(), (crate::file_icons::EDGE as i32).into()],
                )?
                .l()?;
            if icon.is_null() {
                return Ok(None);
            }
            env.convert_byte_array(jni::objects::JByteArray::from(icon))
                .map(Some)
        });
        if result.is_err() {
            let _ = env.exception_clear();
        }
        let png = result.ok()??;
        Some(
            image::load_from_memory_with_format(&png, image::ImageFormat::Png)
                .ok()?
                .into_rgba8(),
        )
    }
}

/// The installer is packaged only in the Dev source set. Resolve it with
/// the activity's loader, since the Slint event loop is attached via JNI.
#[cfg(all(dev_updater, feature = "production"))]
fn dev_install(activity: &Object, path: &std::path::Path, digest: Option<&[u8; 32]>) -> i32 {
    let Some(path) = path.to_str().filter(|_| platform::tester_build()) else {
        return 0;
    };
    activity
        .storage(|env, obj| {
            let loader = env
                .call_method(obj, "getClassLoader", "()Ljava/lang/ClassLoader;", &[])?
                .l()?;
            let name = env.new_string("com.bododownload.client.slint.DevUpdateProvider")?;
            let installer = env
                .call_method(
                    loader,
                    "loadClass",
                    "(Ljava/lang/String;)Ljava/lang/Class;",
                    &[(&name).into()],
                )?
                .l()?;
            let apk = env.new_string(path)?;
            if let Some(digest) = digest {
                let expected = env.byte_array_from_slice(digest)?;
                env.call_static_method(
                    JClass::from(installer),
                    "installInBackground",
                    "(Landroid/app/Activity;Ljava/lang/String;[B)I",
                    &[obj.into(), (&apk).into(), (&expected).into()],
                )?
                .i()
            } else {
                env.call_static_method(
                    JClass::from(installer),
                    "install",
                    "(Landroid/app/Activity;Ljava/lang/String;)Z",
                    &[obj.into(), (&apk).into()],
                )?
                .z()
                .map(i32::from)
            }
        })
        .unwrap_or(0)
}

#[cfg(all(dev_updater, feature = "production"))]
pub(crate) fn install_dev_update(path: &std::path::Path) -> bool {
    Object::activity().is_ok_and(|activity| dev_install(&activity, path, None) == 1)
}

/// Capture the activity on Slint's thread and invoke on a blocking worker.
/// None defers while visible. Some(false) leaves the manual action available.
#[cfg(all(dev_updater, feature = "production"))]
pub(crate) fn background_dev_installer(
) -> impl Fn(&std::path::Path, &[u8; 32]) -> Option<bool> + Send + Sync + 'static {
    let activity = Object::activity().ok();
    move |path, digest| match activity
        .as_ref()
        .map(|a| dev_install(a, path, Some(digest)))
    {
        Some(-1) => None,
        Some(1) => Some(true),
        _ => Some(false),
    }
}

/// Whether updates may only come from Google Play. Anything short of a clear answer means yes.
#[cfg(feature = "production")]
pub fn updates_from_play() -> bool {
    let Ok(activity) = Object::activity() else {
        return true;
    };
    let Ok(mut env) = activity.vm.attach_current_thread() else {
        return true;
    };
    env.call_method(&activity.object, "updatesFromPlay", "()Z", &[])
        .and_then(|v| v.z())
        .unwrap_or(true)
}

pub fn motion() -> bool {
    let Ok(activity) = Object::activity() else {
        return false;
    };
    let Ok(mut env) = activity.vm.attach_current_thread() else {
        return false;
    };
    env.call_method(&activity.object, "reduceMotion", "()Z", &[])
        .and_then(|value| value.z())
        .unwrap_or(false)
}
pub fn dispatch(cmd: &str, value: &str) {
    ACTIVITY.with(|cell| {
        if let Some(activity) = cell.borrow().as_ref() {
            activity.dispatch(cmd, value)
        }
    });
}
pub fn connect(app: &App) -> Result<(), Box<dyn std::error::Error>> {
    let activity = Arc::new(Object::activity()?);
    WINDOW.with(|cell| cell.replace(Some(app.as_weak())));
    ACTIVITY.with(|cell| cell.replace(Some(activity.clone())));
    activity.dispatch("attach", "");
    Ok(())
}
/// Android closed this window. The system waits for this thread, so only tell the supervisor.
/// Downloads go on in the service, and without any the queue rests until a window opens.
pub fn disconnect() {
    ACTIVITY.with(|cell| cell.replace(None));
    WINDOW.with(|cell| cell.replace(None));
    if ATTACHED.take() {
        if let Some(process) = process().as_ref() {
            process.background.detach();
        }
    }
}

/// Android takes the surface of a window in the background and gives it a new one to return.
pub fn window_event(event: &PollEvent<'_>) {
    if !matches!(event, PollEvent::Main(MainEvent::InitWindow { .. })) {
        return;
    }
    WINDOW.with(|cell| {
        if let Some(app) = cell.borrow().as_ref().and_then(|w| w.upgrade()) {
            crate::lifecycle::remeasure(app.window());
        }
    });
}

// Android waits for the main thread, and a pause saves the queue.
#[no_mangle]
pub extern "system" fn Java_com_bododownload_client_slint_TransferHost_timedOut(
    _env: JNIEnv<'_>,
    _class: JClass<'_>,
) {
    if let Ok(runtime) = runtime() {
        runtime.spawn_blocking(|| {
            if let Some(process) = process().as_ref() {
                process.background.pause_all();
            }
        });
    }
}

#[no_mangle]
pub extern "system" fn Java_com_bododownload_client_slint_DownloadActivity_keyboardInset(
    _env: JNIEnv<'_>,
    _class: JClass<'_>,
    pixels: jni::sys::jint,
) {
    let _ = slint::invoke_from_event_loop(move || {
        WINDOW.with(|cell| {
            if let Some(app) = cell.borrow().as_ref().and_then(|w| w.upgrade()) {
                app.set_keyboard_inset_px(pixels);
            }
        });
    });
}

#[no_mangle]
pub extern "system" fn Java_com_bododownload_client_slint_DownloadActivity_event(
    mut env: JNIEnv<'_>,
    _class: JClass<'_>,
    action: JString<'_>,
    value: JString<'_>,
) {
    let Ok(cmd) = env.get_string(&action).map(String::from) else {
        return;
    };
    let Ok(text) = env.get_string(&value).map(String::from) else {
        return;
    };
    let _ = slint::invoke_from_event_loop(move || {
        WINDOW.with(|cell| {
            let Some(app) = cell.borrow().as_ref().and_then(|w| w.upgrade()) else {
                return;
            };
            let s = app.global::<Session>();
            match cmd.as_str() {
                "share" => match links::review::shared(&text) {
                    Ok(urls) => {
                        let urls: Vec<_> = urls.iter().map(|url| url.as_str()).collect();
                        s.set_shared_link(urls.join(" ").into());
                        s.invoke_open_shared();
                    }
                    Err(error) => s.invoke_act(crate::ActionId::Notify, error.into()),
                },
                "scanned" => crate::network::scanned(&app, text),
                "opened" => crate::network::opened(&app, &text),
                "keyboard-dismissed" => app.invoke_focus_queue(),
                "back" if s.get_release_modal() => {}
                "back" if s.get_opened() || s.get_setting() != crate::Setting::None => {
                    s.invoke_dismiss()
                }
                "back" if s.get_chosen() > 0 => s.invoke_act(crate::ActionId::Clear, "".into()),
                "back" if s.get_ready() => s.invoke_tab(false),
                "back" => dispatch("background", ""),
                _ => (),
            }
        })
    });
}

// The camera worker invokes this synchronously while its Image is open. Copy
// the luminance rows without padding and release the JNI view before returning.
#[no_mangle]
pub unsafe extern "system" fn Java_com_bododownload_client_slint_ScanActivity_decode(
    env: JNIEnv<'_>,
    _class: JClass<'_>,
    data: jni::objects::JByteBuffer<'_>,
    width: i32,
    height: i32,
    stride: i32,
) -> jni::sys::jstring {
    let read = || -> Option<jni::sys::jstring> {
        if !(1..=1280).contains(&width)
            || !(1..=960).contains(&height)
            || !(width..=8192).contains(&stride)
        {
            return None;
        }
        let (w, h, pitch) = (width as usize, height as usize, stride as usize);
        let bytes = (h - 1) * pitch + w;
        if env.get_direct_buffer_capacity(&data).ok()? < bytes {
            return None;
        }
        let ptr = env.get_direct_buffer_address(&data).ok()?;
        let plane = unsafe { std::slice::from_raw_parts(ptr, bytes) };
        let mut luma = Vec::with_capacity(w * h);
        for row in plane.chunks(pitch) {
            luma.extend_from_slice(&row[..w]);
        }
        let mut scanner = quircs::Quirc::default();
        for qr in scanner.identify(w, h, &luma).flatten() {
            if let Ok(decoded) = qr.decode() {
                let text = std::str::from_utf8(&decoded.payload).ok()?;
                return Some(env.new_string(text).ok()?.into_raw());
            }
        }
        None
    };
    std::panic::catch_unwind(std::panic::AssertUnwindSafe(read))
        .ok()
        .flatten()
        .unwrap_or(std::ptr::null_mut())
}
