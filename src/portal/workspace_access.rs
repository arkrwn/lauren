//! Workspace permissions are independent of agent tools and chat permissions.
//! Host-terminal access deliberately has no group grant in this first slice.
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub(super) enum Permission {
    Notes,
    Files,
    Tasks,
    /// Create, edit, move and trash files in the profile workspace. Stored
    /// apart from the original three bits so older builds keep reading the
    /// group masks they know.
    FilesWrite,
}

impl Permission {
    fn bit(self) -> i64 {
        match self {
            Self::Notes => 1,
            Self::Files => 2,
            Self::Tasks => 4,
            Self::FilesWrite => 8,
        }
    }

    pub(super) fn mask(entries: &[Self]) -> Option<i64> {
        let mut mask = 0;
        for entry in entries {
            let bit = entry.bit();
            if mask & bit != 0 {
                return None;
            }
            mask |= bit;
        }
        Some(mask)
    }

    pub(super) fn from_mask(mask: i64) -> Vec<Self> {
        [Self::Notes, Self::Files, Self::Tasks, Self::FilesWrite]
            .into_iter()
            .filter(|entry| mask & entry.bit() != 0)
            .collect()
    }

    #[cfg(test)]
    fn effective(grants: i64, denied: i64) -> Vec<Self> {
        Self::from_mask(grants & !denied)
    }
}

#[cfg(test)]
mod tests {
    use super::Permission::*;

    #[test]
    fn permissions_default_deny_and_user_rules_can_only_narrow() {
        use super::Permission;
        assert_eq!(Permission::effective(0, 0), []);
        assert_eq!(Permission::effective(Notes.bit(), Files.bit()), [Notes]);
        assert_eq!(Permission::effective(Notes.bit(), Notes.bit()), []);
        assert_eq!(
            Permission::effective(Notes.bit() | Files.bit() | Tasks.bit(), Files.bit()),
            [Notes, Tasks]
        );
        assert_eq!(Permission::mask(&[Notes, Notes]), None);
        assert_eq!(Permission::mask(&[Files, FilesWrite]), Some(10));
        assert_eq!(
            Permission::effective(Files.bit() | FilesWrite.bit(), FilesWrite.bit()),
            [Files]
        );
        assert_eq!(
            serde_json::to_string(&FilesWrite).unwrap(),
            "\"files_write\""
        );
        assert!(serde_json::from_str::<Permission>("\"terminal\"").is_err());
    }
}
