pub(crate) fn remove_entry(service: &str, account: &str) -> Result<(), String> {
    use security_framework::os::macos::keychain::{SecKeychain, SecPreferencesDomain};
    // keyring 3.6's macOS delete reads the item data and ignores the delete status.
    // Address the same user-domain default keychain with a data-free SecItemDelete.
    let keychain = SecKeychain::default_for_domain(SecPreferencesDomain::User).map_err(|e| {
        format!(
            "Open current user keychain for credential cleanup ({}): {e}",
            e.code()
        )
    })?;
    remove_from_keychain(&keychain, service, account)
}

fn remove_from_keychain(
    keychain: &security_framework::os::macos::keychain::SecKeychain,
    service: &str,
    account: &str,
) -> Result<(), String> {
    use security_framework::item::{ItemClass, ItemSearchOptions};
    match ItemSearchOptions::new()
        .keychains(std::slice::from_ref(keychain))
        .class(ItemClass::generic_password())
        .service(service)
        .account(account)
        .delete()
    {
        Ok(()) => Ok(()),
        Err(e) if e.code() == -25300 => Ok(()), // errSecItemNotFound
        Err(e) => Err(format!("Remove local keychain entry ({}): {e}", e.code())),
    }
}
