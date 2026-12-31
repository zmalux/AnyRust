//! Abrir junto com o Windows.
//!
//! O jeito comum, a chave `Run` do registro, não serve para um programa que pede
//! administrador: o Windows mostraria o pedido a cada vez que a pessoa entrasse.
//! Instalado, o AnyRust usa uma tarefa agendada, que já nasce com a permissão.
//!
//! Isso só é seguro com o programa em uma pasta que exige administrador para
//! mudar. Fora dela, qualquer programa da conta poderia trocar o executável e
//! ganhar a permissão na próxima entrada. Por isso, a cópia avulsa usa `Run` e
//! abre sem ser administrador.

use std::{
    path::{Path, PathBuf},
    ptr::null_mut,
};

use anyhow::{Context, Result, anyhow, bail};
use windows::{
    Win32::{
        Foundation::{E_ACCESSDENIED, ERROR_FILE_NOT_FOUND},
        System::{
            Com::{
                CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx,
                CoUninitialize,
            },
            TaskScheduler::{
                ITaskFolder, ITaskService, TASK_CREATE_OR_UPDATE, TASK_LOGON_INTERACTIVE_TOKEN,
                TaskScheduler,
            },
            Variant::VARIANT,
        },
    },
    core::{BSTR, HRESULT},
};
use windows_sys::Win32::{
    Foundation::{CloseHandle, GetLastError, HANDLE, LocalFree},
    Security::{Authorization::*, PSECURITY_DESCRIPTOR, SECURITY_ATTRIBUTES},
    System::{Com::CoTaskMemFree, Registry::*, Threading::*},
    UI::{
        Shell::{FOLDERID_ProgramFiles, SHGetKnownFolderPath},
        WindowsAndMessaging::{ASFW_ANY, AllowSetForegroundWindow},
    },
};

use super::sys::{is_elevated, wide};

/// Aberto pelo Windows: começa minimizado e sem pedir nada.
pub const AT_LOGIN: &str = "--inicio";
const NAME: &str = "AnyRust";
const RUN: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Startup {
    Off,
    /// Abre com a permissão de administrador, sem perguntar.
    Admin,
    /// Abre sem a permissão.
    Plain,
}

pub fn state() -> Startup {
    match tasks(|t| Ok(unsafe { t.GetTask(&BSTR::from(NAME)) }.map(|_| ())?)) {
        Ok(()) => return Startup::Admin,
        // Existe, mas foi criada com mais permissão que a desta cópia.
        Err(e) if code(&e) == Some(E_ACCESSDENIED) => return Startup::Admin,
        Err(_) => {}
    }
    if run_value() {
        Startup::Plain
    } else {
        Startup::Off
    }
}

pub fn set(on: bool) -> Result<()> {
    if !on {
        delete_run()?;
        return delete_task();
    }
    let exe = std::env::current_exe()?;
    if is_elevated() && is_protected(&exe) {
        create_task(&exe)?;
        delete_run()
    } else {
        // Uma tarefa antiga abriria outra cópia, talvez de outro lugar.
        delete_task()?;
        write_run(&exe)
    }
}

/// Se está em Arquivos de Programas, onde só um administrador escreve.
fn is_protected(exe: &Path) -> bool {
    program_files().is_some_and(|p| exe.starts_with(p))
}

/// Pergunta ao sistema. A variável de ambiente pode ser trocada pela conta.
fn program_files() -> Option<PathBuf> {
    use std::os::windows::ffi::OsStringExt;
    let mut p = null_mut();
    // SAFETY: em caso de sucesso, `p` termina em zero, e é liberado uma vez.
    unsafe {
        let r = SHGetKnownFolderPath(&FOLDERID_ProgramFiles, 0, null_mut(), &raw mut p);
        let out = (r == 0 && !p.is_null()).then(|| {
            let n = (0..).take_while(|&i| *p.add(i) != 0).count();
            std::ffi::OsString::from_wide(std::slice::from_raw_parts(p, n)).into()
        });
        CoTaskMemFree(p.cast());
        out
    }
}

fn code(e: &anyhow::Error) -> Option<HRESULT> {
    e.downcast_ref::<windows::core::Error>().map(|e| e.code())
}

/// O COM fica numa thread própria: a da janela já o iniciou de outro modo.
fn tasks<R: Send>(f: impl FnOnce(&ITaskFolder) -> Result<R> + Send) -> Result<R> {
    std::thread::scope(|s| {
        s.spawn(|| {
            // SAFETY: a thread é nova, e os objetos somem antes do CoUninitialize.
            unsafe {
                CoInitializeEx(None, COINIT_MULTITHREADED).ok()?;
                let r = (|| {
                    let s: ITaskService =
                        CoCreateInstance(&TaskScheduler, None, CLSCTX_INPROC_SERVER)?;
                    let no = VARIANT::default();
                    s.Connect(&no, &no, &no, &no)?;
                    f(&s.GetFolder(&BSTR::from("\\"))?)
                })();
                CoUninitialize();
                r
            }
        })
        .join()
        .map_err(|_| anyhow!("o Agendador de Tarefas não respondeu"))?
    })
}

fn create_task(exe: &Path) -> Result<()> {
    let user = user_name()?;
    let xml = task_xml(exe, &user)?;
    tasks(|t| {
        let no = VARIANT::default();
        // SAFETY: os textos vivem durante a chamada.
        unsafe {
            t.RegisterTask(
                &BSTR::from(NAME),
                &BSTR::from(xml),
                TASK_CREATE_OR_UPDATE.0,
                &VARIANT::from(BSTR::from(user)),
                &no,
                TASK_LOGON_INTERACTIVE_TOKEN,
                &no,
            )
        }?;
        Ok(())
    })
    .context("o Windows não aceitou a tarefa")
}

fn delete_task() -> Result<()> {
    // SAFETY: o texto vive durante a chamada.
    let r = tasks(|t| Ok(unsafe { t.DeleteTask(&BSTR::from(NAME), 0) }?));
    match r {
        Err(e) if code(&e) == Some(HRESULT::from_win32(ERROR_FILE_NOT_FOUND.0)) => Ok(()),
        Err(e) if code(&e) == Some(E_ACCESSDENIED) => {
            bail!("abra o AnyRust como administrador para mudar isto")
        }
        r => r,
    }
}

fn user_name() -> Result<String> {
    use windows_sys::Win32::Security::Authentication::Identity::{
        GetUserNameExW, NameSamCompatible,
    };
    let mut b = [0u16; 512];
    let mut n = b.len() as u32;
    // SAFETY: `n` traz o tamanho de `b`.
    if !unsafe { GetUserNameExW(NameSamCompatible, b.as_mut_ptr(), &raw mut n) } {
        bail!("não foi possível saber qual é esta conta");
    }
    Ok(String::from_utf16_lossy(&b[..n as usize]))
}

fn escape(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
}

/// Sem prazo para acabar, também na bateria, e com prioridade normal: o padrão
/// das tarefas é rodar devagar e parar depois de três dias.
fn task_xml(exe: &Path, user: &str) -> Result<String> {
    let exe = escape(exe.to_str().context("caminho com caracteres inválidos")?);
    let user = escape(user);
    Ok(format!(
        r#"<?xml version="1.0"?>
<Task version="1.2" xmlns="http://schemas.microsoft.com/windows/2004/02/mit/task">
  <RegistrationInfo><Description>Abre o AnyRust quando você entra no Windows.</Description></RegistrationInfo>
  <Triggers><LogonTrigger><UserId>{user}</UserId></LogonTrigger></Triggers>
  <Principals><Principal id="a"><UserId>{user}</UserId><LogonType>InteractiveToken</LogonType><RunLevel>HighestAvailable</RunLevel></Principal></Principals>
  <Settings>
    <MultipleInstancesPolicy>IgnoreNew</MultipleInstancesPolicy>
    <DisallowStartIfOnBatteries>false</DisallowStartIfOnBatteries>
    <StopIfGoingOnBatteries>false</StopIfGoingOnBatteries>
    <ExecutionTimeLimit>PT0S</ExecutionTimeLimit>
    <Priority>5</Priority>
  </Settings>
  <Actions Context="a"><Exec><Command>"{exe}"</Command><Arguments>{AT_LOGIN}</Arguments></Exec></Actions>
</Task>"#
    ))
}

fn run_value() -> bool {
    // SAFETY: os textos terminam em zero; sem destino, só confere se existe.
    unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            wide(RUN).as_ptr(),
            wide(NAME).as_ptr(),
            RRF_RT_REG_SZ,
            null_mut(),
            null_mut(),
            null_mut(),
        ) == 0
    }
}

fn write_run(exe: &Path) -> Result<()> {
    let mut v = std::ffi::OsString::from("\"");
    v.push(exe);
    v.push(format!("\" {AT_LOGIN}"));
    let v = wide(v);
    // SAFETY: o tamanho é o de `v` em bytes, com o zero do fim.
    let r = unsafe {
        RegSetKeyValueW(
            HKEY_CURRENT_USER,
            wide(RUN).as_ptr(),
            wide(NAME).as_ptr(),
            REG_SZ,
            v.as_ptr().cast(),
            (v.len() * 2) as u32,
        )
    };
    check(r)
}

fn delete_run() -> Result<()> {
    // SAFETY: os textos terminam em zero.
    let r =
        unsafe { RegDeleteKeyValueW(HKEY_CURRENT_USER, wide(RUN).as_ptr(), wide(NAME).as_ptr()) };
    if r == ERROR_FILE_NOT_FOUND.0 {
        return Ok(());
    }
    check(r)
}

fn check(r: u32) -> Result<()> {
    if r != 0 {
        return Err(std::io::Error::from_raw_os_error(r as i32).into());
    }
    Ok(())
}

const SHOW_EVENT: &str = r"Local\AnyRust-mostrar";

/// Pede para a cópia já aberta aparecer. `false` se não houver nenhuma.
pub fn show_running() -> bool {
    // SAFETY: o nome termina em zero, e o evento é fechado uma vez.
    unsafe {
        let h = OpenEventW(EVENT_MODIFY_STATE, 0, wide(SHOW_EVENT).as_ptr());
        if h.is_null() {
            return false;
        }
        // Só quem está na frente pode passar a vez a outro programa.
        AllowSetForegroundWindow(ASFW_ANY);
        let ok = SetEvent(h) != 0;
        CloseHandle(h);
        ok
    }
}

/// Chama `f` sempre que outra cópia for aberta. Vale até o programa acabar.
pub fn on_show(f: impl Fn() + Send + 'static) {
    // A cópia comum precisa avisar a de administrador, o que o Windows barra por
    // padrão. Daí a permissão explícita, que só dá para usar neste evento.
    let sddl = wide("D:(A;;GA;;;SY)(A;;GA;;;BA)(A;;0x100002;;;IU)S:(ML;;NW;;;ME)");
    // SAFETY: o descritor vive até depois de o evento ser criado.
    let event = unsafe {
        let mut sd: PSECURITY_DESCRIPTOR = null_mut();
        if ConvertStringSecurityDescriptorToSecurityDescriptorW(
            sddl.as_ptr(),
            SDDL_REVISION_1,
            &raw mut sd,
            null_mut(),
        ) == 0
        {
            tracing::warn!("aviso entre cópias: {}", std::io::Error::last_os_error());
            return;
        }
        let attrs = SECURITY_ATTRIBUTES {
            nLength: size_of::<SECURITY_ATTRIBUTES>() as u32,
            lpSecurityDescriptor: sd,
            bInheritHandle: 0,
        };
        let h = CreateEventW(&raw const attrs, 0, 0, wide(SHOW_EVENT).as_ptr());
        let e = GetLastError();
        LocalFree(sd);
        if h.is_null() {
            tracing::warn!("aviso entre cópias: erro {e}");
            return;
        }
        h as usize
    };
    std::thread::spawn(move || {
        // SAFETY: o evento fica aberto enquanto o programa existir.
        while unsafe { WaitForSingleObject(event as HANDLE, INFINITE) } == 0 {
            f();
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_program_files_gets_the_admin_task() {
        let p = program_files().unwrap();
        assert!(is_protected(&p.join(r"AnyRust\AnyRust.exe")));
        assert!(!is_protected(Path::new(
            r"C:\Users\a\Downloads\AnyRust.exe"
        )));
        // Outra pasta com o mesmo começo de nome.
        let mut fake = p.into_os_string();
        fake.push(" Falso");
        assert!(!is_protected(&PathBuf::from(fake).join("AnyRust.exe")));
    }

    #[test]
    fn a_second_copy_wakes_the_first() {
        assert!(!show_running());
        let (tx, rx) = std::sync::mpsc::channel();
        on_show(move || tx.send(()).unwrap());
        assert!(show_running());
        rx.recv_timeout(std::time::Duration::from_secs(5)).unwrap();
    }

    /// Mexe no registro e nas tarefas desta conta: só na CI.
    #[test]
    #[ignore = "muda o início do Windows"]
    fn turns_on_and_off() {
        set(true).unwrap();
        assert_eq!(state(), Startup::Plain);
        set(false).unwrap();
        assert_eq!(state(), Startup::Off);
        set(false).unwrap();
        create_task(Path::new(r"C:\Program Files\Any & Rust\AnyRust.exe")).unwrap();
        assert_eq!(state(), Startup::Admin);
        set(false).unwrap();
        assert_eq!(state(), Startup::Off);
    }
}
