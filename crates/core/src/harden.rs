//! Restrições que o próprio programa se impõe antes de abrir a rede.
//!
//! O AnyRust nunca precisa abrir outro programa. Pedir ao sistema que proíba isso
//! tira de um invasor o passo seguinte a uma falha de memória: abrir um terminal.

/// Aplica tudo o que o sistema oferecer. Chame no começo do `main`, antes de
/// criar threads. Devolve o que não pôde ser aplicado.
pub fn apply() -> Vec<String> {
    imp::apply()
}

#[cfg(windows)]
mod imp {
    use windows_sys::Win32::System::{
        LibraryLoader::{LOAD_LIBRARY_SEARCH_SYSTEM32, SetDefaultDllDirectories, SetDllDirectoryW},
        Threading::{
            PROCESS_MITIGATION_POLICY, ProcessChildProcessPolicy,
            ProcessExtensionPointDisablePolicy, ProcessImageLoadPolicy, SetProcessMitigationPolicy,
        },
    };

    pub fn apply() -> Vec<String> {
        let mut failed = Vec::new();
        // SAFETY: a string vazia termina em zero.
        let ok = unsafe {
            // DLLs só do sistema, nunca da pasta do programa nem da pasta atual.
            SetDllDirectoryW([0u16].as_ptr()) != 0
                && SetDefaultDllDirectories(LOAD_LIBRARY_SEARCH_SYSTEM32) != 0
        };
        if !ok {
            failed.push(format!(
                "busca de DLLs: {}",
                std::io::Error::last_os_error()
            ));
        }
        // Os valores são os campos de bits de cada política, na ordem do winnt.h.
        let policies: [(&str, PROCESS_MITIGATION_POLICY, u32); 3] = [
            // NoChildProcessCreation
            ("abrir programas", ProcessChildProcessPolicy, 1),
            // DisableExtensionPoints: AppInit_DLLs, ganchos globais e afins.
            ("extensões antigas", ProcessExtensionPointDisablePolicy, 1),
            // NoRemoteImages | NoLowMandatoryLabelImages | PreferSystem32Images
            ("imagens remotas", ProcessImageLoadPolicy, 0b111),
        ];
        for (name, policy, flags) in policies {
            // SAFETY: estas políticas recebem um DWORD.
            let ok = unsafe {
                SetProcessMitigationPolicy(policy, (&raw const flags).cast(), size_of::<u32>())
            };
            if ok == 0 {
                failed.push(format!("{name}: {}", std::io::Error::last_os_error()));
            }
        }
        failed
    }
}

#[cfg(all(
    target_os = "linux",
    any(target_arch = "x86_64", target_arch = "aarch64")
))]
mod imp {
    use seccompiler::{BpfProgram, SeccompAction, SeccompFilter};

    pub fn apply() -> Vec<String> {
        let r = (|| -> anyhow::Result<()> {
            let filter = SeccompFilter::new(
                [(libc::SYS_execve, vec![]), (libc::SYS_execveat, vec![])].into(),
                SeccompAction::Allow,
                SeccompAction::Errno(libc::EPERM as u32),
                std::env::consts::ARCH.try_into()?,
            )?;
            let program: BpfProgram = filter.try_into()?;
            seccompiler::apply_filter_all_threads(&program)?;
            Ok(())
        })();
        r.err()
            .map(|e| format!("abrir programas: {e}"))
            .into_iter()
            .collect()
    }
}

#[cfg(not(any(
    windows,
    all(
        target_os = "linux",
        any(target_arch = "x86_64", target_arch = "aarch64")
    )
)))]
mod imp {
    pub fn apply() -> Vec<String> {
        Vec::new()
    }
}

#[cfg(all(
    test,
    any(
        windows,
        all(
            target_os = "linux",
            any(target_arch = "x86_64", target_arch = "aarch64")
        )
    )
))]
mod tests {
    use std::process::Command;

    fn shell() -> Command {
        if cfg!(windows) {
            let mut c = Command::new("cmd.exe");
            c.args(["/C", "exit 0"]);
            c
        } else {
            let mut c = Command::new("/bin/sh");
            c.args(["-c", "exit 0"]);
            c
        }
    }

    /// Roda em um processo só dela: a restrição não pode ser desfeita.
    #[test]
    #[ignore = "chamada por `no_program_can_be_started`"]
    fn child() {
        assert!(
            shell().status().unwrap().success(),
            "o teste precisa do shell"
        );
        assert_eq!(super::apply(), Vec::<String>::new());
        assert!(shell().status().is_err(), "o shell abriu mesmo assim");
        let t = std::thread::spawn(|| shell().status().is_err());
        assert!(t.join().unwrap(), "outra thread conseguiu abrir o shell");
    }

    #[test]
    fn no_program_can_be_started() {
        let out = Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "harden::tests::child",
                "--ignored",
                "--nocapture",
            ])
            .output()
            .unwrap();
        let text = String::from_utf8_lossy(&out.stdout);
        assert!(
            out.status.success() && text.contains("1 passed"),
            "{text}\n{}",
            String::from_utf8_lossy(&out.stderr)
        );
    }
}
