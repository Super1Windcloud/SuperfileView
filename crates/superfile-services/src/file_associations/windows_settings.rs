const DEFAULT_APPS: &str = "ms-settings:defaultapps";

pub(super) fn default_apps_url(
    version: Option<(u32, u32)>,
    application: Option<(bool, &str)>,
) -> String {
    let can_target = version.is_some_and(|(build, revision)| match build {
        22000 => revision >= 1817,
        22621 => revision >= 1555,
        22631.. => true,
        _ => false,
    });
    if can_target && let Some((per_user, name)) = application {
        let key = if per_user {
            "registeredAppUser"
        } else {
            "registeredAppMachine"
        };
        let escaped = url::form_urlencoded::byte_serialize(name.as_bytes())
            .collect::<String>()
            .replace('+', "%20");
        format!("{DEFAULT_APPS}?{key}={escaped}")
    } else {
        DEFAULT_APPS.into()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_apps_targets_the_registered_name_on_supported_builds() {
        assert_eq!(
            default_apps_url(Some((22621, 1555)), Some((true, "A B+C&文"))),
            "ms-settings:defaultapps?registeredAppUser=A%20B%2BC%26%E6%96%87"
        );
        assert_eq!(
            default_apps_url(Some((22631, 0)), Some((false, "Superfile"))),
            "ms-settings:defaultapps?registeredAppMachine=Superfile"
        );
        for version in [
            Some((19045, 9000)),
            Some((22000, 1816)),
            Some((22621, 1554)),
            None,
        ] {
            assert_eq!(
                default_apps_url(version, Some((true, "Superfile"))),
                DEFAULT_APPS
            );
        }
        assert_eq!(default_apps_url(Some((26100, 0)), None), DEFAULT_APPS);
    }
}
