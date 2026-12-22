//! Keep JNI work out of Slint bindings. The service receives worker completion
//! even when Android suspends the window's event loop.
use crate::{links, platform, App, Session};
use bododownload_engine::{DownloadErrorCode, DownloadState, Engine, Publisher};
use jni::{
    objects::{GlobalRef, JClass, JObject, JString},
    JNIEnv, JavaVM,
};
use slint::ComponentHandle;
use std::{cell::RefCell, sync::Arc};

struct Activity {
    vm: JavaVM,
    object: GlobalRef,
}
thread_local! {
    static WINDOW:RefCell<Option<slint::Weak<App>>>=const{RefCell::new(None)};
    static ACTIVITY:RefCell<Option<Arc<Activity>>>=const{RefCell::new(None)};
    static ENGINE:RefCell<Option<Engine>>=const{RefCell::new(None)};
}
impl Activity {
    fn current() -> Result<Self, Box<dyn std::error::Error>> {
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

impl Activity {
    fn storage<T>(
        &self,
        f: impl FnOnce(&mut JNIEnv, &JObject) -> jni::errors::Result<T>,
    ) -> std::io::Result<T> {
        let mut env = self
            .vm
            .attach_current_thread()
            .map_err(std::io::Error::other)?;
        let result = env.with_local_frame(10, |env| f(env, self.object.as_obj()));
        result.map_err(|_| {
            let _ = env.exception_clear();
            std::io::Error::other(
                "Could not access Downloads. Check storage space and access, then retry.",
            )
        })
    }
}

pub(crate) fn condition_reader() -> impl Fn() -> i32 + Send + Sync {
    let activity = Activity::current().ok();
    move || {
        activity
            .as_ref()
            .and_then(|activity| {
                activity
                    .storage(|env, obj| env.call_method(obj, "transferConditions", "()I", &[])?.i())
                    .ok()
            })
            .unwrap_or_default()
    }
}

pub(crate) fn publisher() -> Result<Arc<dyn Publisher>, Box<dyn std::error::Error>> {
    Ok(Arc::new(Activity::current()?))
}

impl Publisher for Activity {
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
    Activity::current()?.storage(|env, obj| {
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
    if download.state != DownloadState::Completed || private_file(&download) {
        if delete {
            engine.trash(id, platform::trash)?;
        } else {
            engine.remove(id)?;
        }
        // The app may have closed while it saved the copy in Downloads.
        if let Some(activity) = ACTIVITY.with(|slot| slot.borrow().clone()) {
            let _ = activity.storage(|env, obj| {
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
    let activity = ACTIVITY
        .with(|slot| slot.borrow().clone())
        .ok_or_else(|| std::io::Error::other("Activity unavailable"))?;
    let remove = |delete: bool| {
        activity.storage(|env, obj| {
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
fn dev_install(activity: &Activity, path: &std::path::Path, digest: Option<&[u8; 32]>) -> i32 {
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
    Activity::current().is_ok_and(|activity| dev_install(&activity, path, None) == 1)
}

/// Capture the activity on Slint's thread and invoke on a blocking worker.
/// None defers while visible. Some(false) leaves the manual action available.
#[cfg(all(dev_updater, feature = "production"))]
pub(crate) fn background_dev_installer(
) -> impl Fn(&std::path::Path, &[u8; 32]) -> Option<bool> + Send + Sync + 'static {
    let activity = Activity::current().ok();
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
    let Ok(activity) = Activity::current() else {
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
    let Ok(activity) = Activity::current() else {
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
    // The queue also keeps the service while downloads wait to go on by themselves.
    let waiting = cmd == "active"
        && value == "yes"
        && ENGINE.with(|cell| {
            cell.borrow()
                .as_ref()
                .is_some_and(|engine| !engine.has_running_transfers())
        });
    let value = if waiting { "waiting" } else { value };
    ACTIVITY.with(|cell| {
        if let Some(activity) = cell.borrow().as_ref() {
            activity.dispatch(cmd, value)
        }
    });
}
pub fn connect(
    app: &App,
    engine: Engine,
) -> Result<tokio::task::JoinHandle<()>, Box<dyn std::error::Error>> {
    let activity = Arc::new(Activity::current()?);
    WINDOW.with(|cell| cell.replace(Some(app.as_weak())));
    ACTIVITY.with(|cell| cell.replace(Some(activity.clone())));
    ENGINE.with(|cell| cell.replace(Some(engine.clone())));
    activity.dispatch("attach", "");
    let mut events = engine.transfer_events();
    Ok(tokio::spawn(async move {
        loop {
            let event = match events.recv().await {
                Ok(event) => event,
                Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => continue,
                Err(_) => break,
            };
            if !engine.has_continuing_work() {
                activity.dispatch("active", "no");
            }
            let cmd = match event.state {
                DownloadState::Completed => "Download finished",
                DownloadState::Failed
                    if engine.download(&event.id).is_ok_and(|d| {
                        d.error_code == Some(DownloadErrorCode::LinkRefreshRequired)
                    }) =>
                {
                    "Download needs a fresh link"
                }
                DownloadState::Failed => "Download failed",
                _ => continue,
            };
            activity.dispatch(cmd, &event.file_name);
        }
    }))
}
pub fn disconnect() {
    // Android can close the window at any time, for example to apply a new
    // theme. Save which downloads go on when it opens again. The system waits
    // for this thread, so give them only a moment to stop.
    if let Some(engine) = ENGINE.with(|cell| cell.take()) {
        engine.suspend_dispatch();
        if engine.checkpoint_before_exit().is_ok() {
            for _ in 0..20 {
                if !engine.has_running_transfers() {
                    break;
                }
                std::thread::sleep(std::time::Duration::from_millis(100));
            }
        }
    }
    ACTIVITY.with(|cell| cell.replace(None));
    WINDOW.with(|cell| cell.replace(None));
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
                "keyboard-dismissed" => app.invoke_focus_queue(),
                "timeout" => s.invoke_act(crate::ActionId::SystemPause, "".into()),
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
