//! Android: ponte com as poucas classes Java que o sistema exige.
//!
//! A captura sai direto da GPU para o codificador de vídeo do aparelho, sem
//! passar pela memória do app. O toque vai pelo serviço de acessibilidade.

mod host;

use std::{
    path::PathBuf,
    sync::{Arc, Mutex, OnceLock},
};

use anyhow::{Result, anyhow};
use eframe::egui;
use jni::{
    JNIEnv, JavaVM,
    objects::{GlobalRef, JClass, JObject, JString, JValue},
};

use winit::platform::android::activity::AndroidApp;

use crate::shell::{Permissions, Shell, Typed};

/// Estado compartilhado com os serviços do Android, que vivem fora da janela.
#[derive(Default)]
struct State {
    activity: Option<GlobalRef>,
    capture: Option<Arc<GlobalRef>>,
    control: Option<Arc<GlobalRef>>,
    typed: Vec<Typed>,
    insets: (i32, i32),
}

static STATE: Mutex<State> = Mutex::new(State {
    activity: None,
    capture: None,
    control: None,
    typed: Vec::new(),
    insets: (0, 0),
});
static CAN_CONTROL: OnceLock<bool> = OnceLock::new();
static VM: OnceLock<JavaVM> = OnceLock::new();
static UI: OnceLock<egui::Context> = OnceLock::new();

fn repaint() {
    if let Some(c) = UI.get() {
        c.request_repaint();
    }
}

/// Executa `f` ligado à máquina virtual e transforma exceções Java em erros.
fn java<R>(f: impl FnOnce(&mut JNIEnv<'_>) -> jni::errors::Result<R>) -> Result<R> {
    let vm = VM
        .get()
        .ok_or_else(|| anyhow!("a JVM ainda não está pronta"))?;
    // Fica ligada até a thread acabar: ligar e desligar a cada chamada custa caro.
    let mut env = vm.attach_current_thread_permanently()?;
    let r = env.with_local_frame(16, |env| {
        let r = f(env);
        if env.exception_check()? {
            env.exception_describe()?;
            env.exception_clear()?;
        }
        r
    });
    r.map_err(|e| anyhow!("Android: {e}"))
}

fn on_activity(name: &str, sig: &str, args: &[JValue<'_, '_>]) {
    let Some(a) = STATE.lock().unwrap().activity.clone() else {
        return;
    };
    if let Err(e) = java(|env| env.call_method(&a, name, sig, args).map(|_| ())) {
        tracing::warn!("{name}: {e:#}");
    }
}

fn remember_vm(env: &JNIEnv<'_>) {
    if let Ok(vm) = env.get_java_vm() {
        let _ = VM.set(vm);
    }
}

fn global(env: &JNIEnv<'_>, o: &JObject<'_>) -> Option<Arc<GlobalRef>> {
    if o.is_null() {
        return None;
    }
    env.new_global_ref(o).ok().map(Arc::new)
}

#[unsafe(no_mangle)]
extern "system" fn Java_io_github_zmalux_anyrust_Bridge_typed(
    mut env: JNIEnv<'_>,
    _: JClass<'_>,
    kind: i32,
    text: JString<'_>,
) {
    let t = match kind {
        1 => Typed::Backspace,
        2 => Typed::Enter,
        _ => match env.get_string(&text) {
            Ok(s) => Typed::Text(s.into()),
            Err(_) => return,
        },
    };
    STATE.lock().unwrap().typed.push(t);
    repaint();
}

#[unsafe(no_mangle)]
extern "system" fn Java_io_github_zmalux_anyrust_Bridge_insets(
    env: JNIEnv<'_>,
    _: JClass<'_>,
    top: i32,
    bottom: i32,
) {
    remember_vm(&env);
    STATE.lock().unwrap().insets = (top, bottom);
    repaint();
}

#[unsafe(no_mangle)]
extern "system" fn Java_io_github_zmalux_anyrust_Bridge_capture(
    env: JNIEnv<'_>,
    _: JClass<'_>,
    service: JObject<'_>,
) {
    remember_vm(&env);
    STATE.lock().unwrap().capture = global(&env, &service);
    repaint();
}

#[unsafe(no_mangle)]
extern "system" fn Java_io_github_zmalux_anyrust_Bridge_control(
    env: JNIEnv<'_>,
    _: JClass<'_>,
    service: JObject<'_>,
) {
    remember_vm(&env);
    STATE.lock().unwrap().control = global(&env, &service);
    repaint();
}

struct AndroidShell;

impl Shell for AndroidShell {
    fn show_keyboard(&self, show: bool) {
        on_activity("keyboard", "(Z)V", &[show.into()]);
    }
    fn immersive(&self, on: bool) {
        on_activity("immersive", "(Z)V", &[on.into()]);
    }
    fn take_typed(&self) -> Vec<Typed> {
        std::mem::take(&mut STATE.lock().unwrap().typed)
    }
    fn permissions(&self) -> Option<Permissions> {
        let s = STATE.lock().unwrap();
        Some(Permissions {
            capture: s.capture.is_some(),
            control: s.control.is_some(),
            can_control: *CAN_CONTROL.get().unwrap_or(&false),
        })
    }
    fn request_capture(&self) {
        on_activity("requestCapture", "()V", &[]);
    }
    fn stop_capture(&self) {
        let c = STATE.lock().unwrap().capture.clone();
        if let Some(c) = c {
            let _ = java(|env| env.call_method(&*c, "stopCapture", "()V", &[]).map(|_| ()));
        }
    }
    fn open_control_settings(&self) {
        on_activity("openControlSettings", "()V", &[]);
    }
    fn haptic(&self) {
        on_activity("haptic", "()V", &[]);
    }
    fn copy(&self, text: &str) {
        copy(text);
    }
    fn insets(&self) -> (i32, i32) {
        STATE.lock().unwrap().insets
    }
}

fn copy(text: &str) {
    let Some(a) = STATE.lock().unwrap().activity.clone() else {
        return;
    };
    let r = java(|env| {
        let t = env.new_string(text)?;
        env.call_method(&a, "copy", "(Ljava/lang/String;)V", &[(&t).into()])
            .map(|_| ())
    });
    if let Err(e) = r {
        tracing::warn!("copiar: {e:#}");
    }
}

/// Notificação de pedido de conexão; `None` tira a que estiver aberta.
pub fn alert(name: Option<&str>) {
    let Some(a) = STATE.lock().unwrap().activity.clone() else {
        return;
    };
    let r = java(|env| {
        let t = match name {
            Some(n) => env.new_string(n)?.into(),
            None => JObject::null(),
        };
        env.call_method(&a, "alert", "(Ljava/lang/String;)V", &[(&t).into()])
            .map(|_| ())
    });
    if let Err(e) = r {
        tracing::warn!("aviso: {e:#}");
    }
}

/// Modelo do aparelho, como "Pixel 8".
fn model() -> String {
    java(|env| {
        let v = env
            .get_static_field("android/os/Build", "MODEL", "Ljava/lang/String;")?
            .l()?;
        Ok(env.get_string(&JString::from(v))?.into())
    })
    .unwrap_or_else(|_| "Celular Android".into())
}

#[unsafe(no_mangle)]
fn android_main(app: AndroidApp) {
    android_logger::init_once(
        android_logger::Config::default()
            .with_max_level(log::LevelFilter::Info)
            .with_tag("AnyRust"),
    );
    // SAFETY: a activity existe enquanto `android_main` estiver rodando, e a
    // referência global a mantém viva depois disso.
    let activity = unsafe { JObject::from_raw(app.activity_as_ptr().cast()) };
    let global = java(|env| env.new_global_ref(&activity));
    std::mem::forget(activity);
    match global {
        Ok(g) => {
            let can = java(|env| env.call_method(&g, "canBeControlled", "()Z", &[])?.z());
            let _ = CAN_CONTROL.set(can.unwrap_or(false));
            STATE.lock().unwrap().activity = Some(g);
        }
        Err(e) => log::error!("activity: {e:#}"),
    }
    let dir: PathBuf = app.internal_data_path().unwrap_or_else(|| "/data".into());
    host::set_download_dir(app.external_data_path());
    let options = eframe::NativeOptions {
        renderer: eframe::Renderer::Glow,
        android_app: Some(app),
        ..Default::default()
    };
    let r = eframe::run_native(
        "AnyRust",
        options,
        Box::new(move |cc| {
            let _ = UI.set(cc.egui_ctx.clone());
            Ok(Box::new(crate::ui::App::new(
                cc,
                Arc::new(host::Phone),
                Arc::new(AndroidShell),
                dir,
                model(),
            )?))
        }),
    );
    if let Err(e) = r {
        log::error!("a janela fechou com erro: {e}");
    }
    // O winit não permite criar outra janela no mesmo processo.
    std::process::exit(0);
}
