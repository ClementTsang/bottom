use std::sync::Arc;

use rustc_hash::FxHashMap as HashMap;

use crate::collection::error::{CollectionError, CollectionResult};

/// Access information like UID -> user and GID -> group mappings.
#[derive(Debug, Default)]
pub struct AccessTable {
    pub uid_user_mapping: HashMap<libc::uid_t, Option<Arc<str>>>,
    pub gid_group_mapping: HashMap<libc::gid_t, Option<Arc<str>>>,
}

impl AccessTable {
    /// Get the username associated with a UID. On first access of a name, it
    /// will be cached for future accesses.
    pub fn uid_to_username(&mut self, uid: libc::uid_t) -> CollectionResult<Arc<str>> {
        if let Some(user) = self.uid_user_mapping.get(&uid) {
            user.clone().ok_or_else(|| "could not get username".into())
        } else {
            // SAFETY: getpwuid returns a null pointer if no passwd entry is
            // found for the uid which we check.
            let passwd = unsafe { libc::getpwuid(uid) };

            if passwd.is_null() {
                self.uid_user_mapping.insert(uid, None);
                Err("passwd is inaccessible".into())
            } else {
                // SAFETY: We return early if passwd is null.
                let username: Arc<str> = unsafe { std::ffi::CStr::from_ptr((*passwd).pw_name) }
                    .to_str()
                    .map_err(|err| CollectionError::General(err.into()))?
                    .into();

                self.uid_user_mapping.insert(uid, Some(username.clone()));

                Ok(username)
            }
        }
    }

    /// Get the group name associated with a GID. On first access of a name, it
    /// will be cached for future accesses.
    pub fn gid_to_group_name(&mut self, gid: libc::gid_t) -> CollectionResult<Arc<str>> {
        if let Some(group) = self.gid_group_mapping.get(&gid) {
            group
                .clone()
                .ok_or_else(|| "could not get group name".into())
        } else {
            // SAFETY: getgrgid returns a null pointer if no group entry is
            // found for the gid which we check.
            let group = unsafe { libc::getgrgid(gid) };

            if group.is_null() {
                self.gid_group_mapping.insert(gid, None);
                Err("group is inaccessible".into())
            } else {
                // SAFETY: We return early if group is null.
                let groupname: Arc<str> = unsafe { std::ffi::CStr::from_ptr((*group).gr_name) }
                    .to_str()
                    .map_err(|err| CollectionError::General(err.into()))?
                    .into();

                self.gid_group_mapping.insert(gid, Some(groupname.clone()));

                Ok(groupname)
            }
        }
    }
}
