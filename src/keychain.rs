#[cfg(all(target_os = "macos", not(test)))]
mod store {
    use security_framework::passwords::{delete_generic_password, get_generic_password, set_generic_password};

    const SERVICE: &str = "dev.leo.code";
    const NOT_FOUND: i32 = -25300;

    pub fn keep(id: &str, secret: &str) -> Result<(), String> {
        set_generic_password(SERVICE, id, secret.as_bytes()).map_err(|_| "Could not save it in your Mac's Keychain.".into())
    }

    pub fn read(id: &str) -> Result<Option<String>, String> {
        match get_generic_password(SERVICE, id) {
            Ok(bytes) => Ok(String::from_utf8(bytes).ok()),
            Err(e) if e.code() == NOT_FOUND => Ok(None),
            Err(_) => Err("Your Mac's Keychain did not let Leo read the key.".into()),
        }
    }

    pub fn forget(id: &str) -> Result<(), String> {
        match delete_generic_password(SERVICE, id) {
            Err(e) if e.code() != NOT_FOUND => Err("Could not delete the key from your Mac's Keychain.".into()),
            _ => Ok(()),
        }
    }
}

#[cfg(any(test, not(target_os = "macos")))]
mod store {
    use std::{collections::BTreeMap, sync::Mutex};

    static KEPT: Mutex<BTreeMap<String, String>> = Mutex::new(BTreeMap::new());

    pub fn keep(id: &str, secret: &str) -> Result<(), String> {
        KEPT.lock().unwrap().insert(id.into(), secret.into());
        Ok(())
    }

    pub fn read(id: &str) -> Result<Option<String>, String> {
        Ok(KEPT.lock().unwrap().get(id).cloned())
    }

    pub fn forget(id: &str) -> Result<(), String> {
        KEPT.lock().unwrap().remove(id);
        Ok(())
    }
}

pub use store::{forget, keep, read};
