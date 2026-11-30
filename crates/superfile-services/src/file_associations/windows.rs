//! Register supported handlers and ask the Windows Shell for effective user defaults.
#![allow(unsafe_code)]
use super::*;
use ::windows::{
    Win32::{
        System::Com::CoTaskMemFree,
        UI::Shell::{
            ASSOC_FILTER_NONE, SHAssocEnumHandlers, SHCNE_ASSOCCHANGED, SHCNF_IDLIST,
            SHChangeNotify,
        },
    },
    core::{PCWSTR, PWSTR},
};
use anyhow::{Context, ensure};
use sha2::{Digest, Sha256};
use std::{collections::BTreeSet, path::PathBuf, ptr};
use windows_registry::{CLASSES_ROOT, CURRENT_USER, LOCAL_MACHINE, Type};

const REGISTERED_APPS: &str = r"Software\RegisteredApplications";

fn owned_string(value: PWSTR) -> Option<String> {
    if value.is_null() {
        return None;
    }
    let result = unsafe { value.to_string() }
        .ok()
        .filter(|value| !value.is_empty());
    unsafe {
        CoTaskMemFree(Some(value.0.cast()));
    }
    result
}

pub(super) fn applications(identifier: &str, cancel: &Cancellation) -> Result<Vec<Application>> {
    let _com = Com::new()?;
    let identifier = identifier.encode_utf16().chain(Some(0)).collect::<Vec<_>>();
    let handlers = unsafe { SHAssocEnumHandlers(PCWSTR(identifier.as_ptr()), ASSOC_FILTER_NONE) }
        .map_err(|error| {
        anyhow::anyhow!("Cannot enumerate compatible applications: {error}")
    })?;
    let mut result = Vec::new();
    loop {
        cancel.check()?;
        let mut next = [None];
        let mut fetched = 0;
        unsafe { handlers.Next(&mut next, Some(&mut fetched)) }.map_err(|error| {
            anyhow::anyhow!("Cannot read the next compatible application: {error}")
        })?;
        let Some(handler) = next[0].take().filter(|_| fetched != 0) else {
            break;
        };
        let Some(id) = unsafe { handler.GetName() }.ok().and_then(owned_string) else {
            continue;
        };
        let name = unsafe { handler.GetUIName() }
            .ok()
            .and_then(owned_string)
            .unwrap_or_else(|| id.clone());
        let path = PathBuf::from(&id);
        result.push(Application {
            name,
            identifier: Some(id),
            path: path.is_absolute().then_some(path),
        });
    }
    Ok(result)
}

pub(super) fn set_default(identifier: &str, application: &Application) -> Result<ChangeResult> {
    Ok(ChangeResult::SystemSettingsRequired {
        url: settings_url(registered_application(identifier, application)),
    })
}

fn settings_url(target: Option<(bool, String)>) -> String {
    let version = LOCAL_MACHINE
        .open(r"Software\Microsoft\Windows NT\CurrentVersion")
        .ok()
        .and_then(|key| {
            let build = key.get_string("CurrentBuildNumber").ok()?.parse().ok()?;
            Some((build, key.get_u32("UBR").unwrap_or(0)))
        });
    super::windows_settings::default_apps_url(
        version,
        target
            .as_ref()
            .map(|(per_user, name)| (*per_user, name.as_str())),
    )
}

fn registered_application(identifier: &str, application: &Application) -> Option<(bool, String)> {
    let executable = application
        .path
        .as_deref()
        .and_then(|path| path.canonicalize().ok());
    for (per_user, hive) in [(true, CURRENT_USER), (false, LOCAL_MACHINE)] {
        let Ok(registrations) = hive.open(REGISTERED_APPS) else {
            continue;
        };
        let Ok(values) = registrations.values() else {
            continue;
        };
        for (name, value) in values {
            let Ok(capabilities) = String::try_from(value) else {
                continue;
            };
            let Ok(prog_id) = hive
                .open(format!(r"{capabilities}\FileAssociations"))
                .and_then(|key| key.get_string(identifier))
            else {
                continue;
            };
            if application
                .identifier
                .as_deref()
                .is_some_and(|id| id.eq_ignore_ascii_case(&prog_id))
                || executable.as_deref().is_some_and(|target| {
                    query(&prog_id, 2)
                        .ok()
                        .flatten()
                        .is_some_and(|path| is_executable(Path::new(&path), target))
                })
            {
                return Some((per_user, name));
            }
        }
    }
    None
}

fn is_executable(path: &Path, expected: &Path) -> bool {
    path.canonicalize().is_ok_and(|path| {
        path.to_string_lossy()
            .eq_ignore_ascii_case(&expected.to_string_lossy())
    })
}

pub(super) fn set_default_for_supported_types() -> Result<BulkChangeResult> {
    let executable = std::env::current_exe()?;
    let application = Application {
        name: "Superfile".into(),
        identifier: None,
        path: Some(executable.clone()),
    };
    let target = match registered_application(".json", &application) {
        Some(target) => target,
        None => (true, register_portable(&executable)?),
    };
    Ok(BulkChangeResult::SystemSettingsRequired {
        url: settings_url(Some(target)),
    })
}

fn register_portable(executable: &Path) -> Result<String> {
    let canonical = executable.canonicalize()?;
    let identity = canonical
        .to_str()
        .context("Cannot register this executable path")?;
    let digest = format!(
        "{:x}",
        Sha256::digest(identity.to_ascii_lowercase().as_bytes())
    );
    let tag = &digest[..16];
    let name = format!("Superfile Portable {tag}");
    let prog_id = format!("Superfile.Portable.{tag}");
    let capabilities = format!(r"Software\Superfile\Portable\{tag}\Capabilities");
    let class_path = format!(r"Software\Classes\{prog_id}");
    let executable = executable
        .to_str()
        .context("Cannot register this executable path")?;
    // Declares this executable as an Open With candidate. Publish the app
    // registration after its ProgID and capabilities are ready.
    let class = CURRENT_USER.create(&class_path)?;
    class.set_string("", "Superfile Document")?;
    let open = class.create(r"shell\open")?;
    open.set_string("FriendlyAppName", "Superfile Portable")?;
    open.create("command")?
        .set_string("", format!(r#""{executable}" "%1""#))?;
    let declarations = CURRENT_USER.create(&capabilities)?;
    declarations.set_string("ApplicationName", "Superfile Portable")?;
    declarations.set_string("ApplicationDescription", "Desktop file viewer and editor")?;
    let associations = declarations.create("FileAssociations")?;
    for suffix in superfile_core::formats::WINDOWS_ASSOCIATION_SUFFIXES {
        let extension = format!(".{suffix}");
        associations.set_string(&extension, &prog_id)?;
        CURRENT_USER
            .create(format!(r"Software\Classes\{extension}\OpenWithProgids"))?
            .set_bytes(&prog_id, Type::Other(0), &[])?;
    }
    CURRENT_USER
        .create(REGISTERED_APPS)?
        .set_string(&name, &capabilities)?;
    unsafe { SHChangeNotify(SHCNE_ASSOCCHANGED, SHCNF_IDLIST, None, None) };
    Ok(name)
}

#[link(name = "Shlwapi")]
unsafe extern "system" {
    fn AssocQueryStringW(
        flags: u32,
        kind: u32,
        association: *const u16,
        extra: *const u16,
        output: *mut u16,
        length: *mut u32,
    ) -> i32;
}
#[link(name = "Ole32")]
unsafe extern "system" {
    fn CoInitializeEx(reserved: *mut std::ffi::c_void, mode: u32) -> i32;
    fn CoUninitialize();
}

struct Com(bool);
impl Com {
    fn new() -> Result<Self> {
        let result = unsafe { CoInitializeEx(ptr::null_mut(), 0) };
        ensure!(
            result >= 0 || result as u32 == 0x8001_0106,
            "Cannot initialize Windows association queries: 0x{result:08X}"
        );
        Ok(Self(result >= 0))
    }
}
impl Drop for Com {
    fn drop(&mut self) {
        if self.0 {
            unsafe {
                CoUninitialize();
            }
        }
    }
}

fn query(extension: &str, kind: u32) -> std::result::Result<Option<String>, i32> {
    let extension = extension.encode_utf16().chain(Some(0)).collect::<Vec<_>>();
    let mut length = 0;
    // The Shell returns S_FALSE and the required UTF-16 length for this size query.
    let result = unsafe {
        AssocQueryStringW(
            0,
            kind,
            extension.as_ptr(),
            ptr::null(),
            ptr::null_mut(),
            &mut length,
        )
    };
    if result as u32 == 0x8007_0483 || result as u32 == 0x8007_0002 {
        return Ok(None);
    }
    if result < 0 || length == 0 || length > 1024 * 1024 {
        return Err(result);
    }
    let mut buffer = vec![0u16; length as usize];
    let result = unsafe {
        AssocQueryStringW(
            0,
            kind,
            extension.as_ptr(),
            ptr::null(),
            buffer.as_mut_ptr(),
            &mut length,
        )
    };
    if result < 0 {
        return Err(result);
    }
    let end = buffer
        .iter()
        .position(|value| *value == 0)
        .unwrap_or(buffer.len());
    let value = String::from_utf16_lossy(&buffer[..end]);
    Ok((!value.is_empty()).then_some(value))
}

pub(super) fn offer_type(_: &Path, extension: &str) -> Result<Option<(String, Application)>> {
    let identifier = format!(".{extension}");
    let executable = std::env::current_exe()?.canonicalize()?;
    let is_running_app = |path: &Path| is_executable(path, &executable);
    let current = query(&identifier, 2).map_err(|code| {
        anyhow::anyhow!(
            "Cannot check the Windows default handler: 0x{:08X}",
            code as u32
        )
    })?;
    if current
        .as_deref()
        .map(Path::new)
        .is_some_and(is_running_app)
    {
        return Ok(None);
    }
    let candidate = applications(&identifier, &Cancellation::default())?
        .into_iter()
        .find(|app| app.path.as_deref().is_some_and(is_running_app));
    Ok(candidate.map(|app| (identifier, app)))
}

pub(super) fn scan(cancel: &Cancellation) -> Result<Snapshot> {
    let _com = Com::new()?;
    let mut snapshot = Snapshot::default();
    let mut extensions = BTreeSet::new();
    for key in CLASSES_ROOT
        .keys()
        .context("Cannot enumerate registered Windows file types")?
    {
        cancel.check()?;
        if key.starts_with('.') && key.len() > 1 {
            extensions.insert(key.to_lowercase());
        }
    }
    // Include per-user extensions even if no merged Classes entry currently exists.
    match CURRENT_USER.open(r"Software\Microsoft\Windows\CurrentVersion\Explorer\FileExts") {
        Ok(key) => {
            for name in key.keys()? {
                cancel.check()?;
                if name.starts_with('.') && name.len() > 1 {
                    extensions.insert(name.to_lowercase());
                }
            }
        }
        Err(error) if error.code().0 as u32 == 0x8007_0002 => {}
        Err(error) => super::warning(
            &mut snapshot,
            format!("Cannot read user file types: {error}"),
        ),
    }
    for extension in extensions {
        cancel.check()?;
        let name = query(&extension, 4);
        let executable = query(&extension, 2);
        let identifier = query(&extension, 20).ok().flatten();
        let mut issue = None;
        let path = executable
            .as_ref()
            .ok()
            .and_then(|value| value.as_ref())
            .map(PathBuf::from);
        let application = match (name, path) {
            (Ok(Some(name)), path) => Some(Application {
                name,
                identifier,
                path,
            }),
            (_, Some(path)) => Some(Application {
                name: path
                    .file_name()
                    .unwrap_or_default()
                    .to_string_lossy()
                    .into_owned(),
                identifier,
                path: Some(path),
            }),
            (Err(error), None) => {
                issue = Some(format!("Windows association query failed: 0x{error:08X}"));
                None
            }
            (Ok(None), None) => {
                if let Err(error) = executable {
                    issue = Some(format!("Windows association query failed: 0x{error:08X}"));
                }
                None
            }
        };
        snapshot.associations.push(Association {
            identifier: extension.clone(),
            extensions: vec![extension.trim_start_matches('.').to_owned()],
            description: query(&extension, 3).ok().flatten().unwrap_or_default(),
            application,
            issue,
        });
    }
    Ok(snapshot)
}
