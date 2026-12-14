//! Pure multi-user store for `screen-fw` (UX audit / owner role model):
//! one `admin` role that configures the device and one `user` role that only
//! controls the screen. No esp-idf or crate dependencies: this file is
//! compiled standalone by `scripts/test.sh` via `rustc --test`, following the
//! `http_util.rs` pattern.
//!
//! SECURITY POSTURE: passwords are stored and compared as plaintext, exactly
//! like the single-credential model this replaces — the accepted
//! cleartext-LAN posture in `contracts.adoc` (trusted household VLAN, no new
//! crypto). Transport and at-rest secrecy are unchanged; this module only
//! adds per-identity accounts and role gating.
//!
//! NVS SIZING MATH (audit X5 discipline): one `user:pass` pair travels in a
//! single Basic header, decoded by `http_util::base64_decode` from a 512-byte
//! load buffer; worst case 32 (username) + 1 (':') + 128 (password) = 161
//! chars -> 216 base64 chars, far under every buffer. Store side: each value
//! is written through `EspNvs::set_str` and read back with the shared
//! `NVS_STR_LOAD_LEN` (512) buffer in `config.rs`, so no stored value can be
//! silently truncated.

/// Hard cap on total accounts (admin + user roles combined).
pub const MAX_USERS: usize = 10;
/// Usernames are restricted to `[A-Za-z0-9_.-]`: no `:` (the Basic auth
/// delimiter), no whitespace or control characters, HTML/JS/shell inert.
pub const MAX_USERNAME_LEN: usize = 32;
/// Password cap sized against the Basic header budget (see module doc).
pub const MAX_PASSWORD_LEN: usize = 128;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Role {
    Admin,
    User,
}

impl Role {
    pub fn as_str(self) -> &'static str {
        match self {
            Role::Admin => "admin",
            Role::User => "user",
        }
    }

    pub fn parse(s: &str) -> Option<Role> {
        match s {
            "admin" => Some(Role::Admin),
            "user" => Some(Role::User),
            _ => None,
        }
    }

    /// NVS encoding for `u<idx>_role` (u8): 0 = admin, 1 = user.
    pub fn to_u8(self) -> u8 {
        match self {
            Role::Admin => 0,
            Role::User => 1,
        }
    }

    pub fn from_u8(v: u8) -> Role {
        if v == 1 {
            Role::User
        } else {
            Role::Admin
        }
    }
}

#[derive(Debug, Clone)]
pub struct UserEntry {
    pub username: String,
    pub password: String,
    pub role: Role,
}

/// Constant-time equality over bytes (mirrors `screen_core::constant_time_eq`;
/// duplicated here to keep this module standalone-host-testable).
fn constant_time_eq(a: &[u8], b: &[u8]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    let mut diff = 0u8;
    for (x, y) in a.iter().zip(b.iter()) {
        diff |= x ^ y;
    }
    diff == 0
}

fn valid_username(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= MAX_USERNAME_LEN
        && name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '.'))
}

fn valid_password(pass: &str) -> bool {
    !pass.is_empty() && pass.len() <= MAX_PASSWORD_LEN
}

/// Serial-derived factory defaults (threat-model T1 pattern): two accounts,
/// both printed on the enclosure label and restored by factory reset.
pub fn seed_defaults(serial: &str) -> Vec<UserEntry> {
    vec![
        UserEntry {
            username: "admin".to_string(),
            password: format!("admin-{serial}"),
            role: Role::Admin,
        },
        UserEntry {
            username: "user".to_string(),
            password: format!("user-{serial}"),
            role: Role::User,
        },
    ]
}

/// Resolve the provision-once device serial (threat model T1): the enclosure
/// label is printed ONCE, so the runtime serial must never follow the
/// compile-time value of a later OTA image. `stored` is the NVS `sernum`
/// value (`None` = key absent; a read *error* is handled by the caller, which
/// falls back to `compiled_in` WITHOUT overwriting). Returns
/// `(serial, provisioned_now)`; the caller writes `sernum` exactly once when
/// `provisioned_now` is true. Whitespace handling: leading/trailing whitespace
/// is trimmed (accidental padding from manual provisioning), interior
/// whitespace is preserved; a stored value that trims to empty is treated as
/// absent and re-provisioned from `compiled_in`.
pub fn resolve_serial(stored: Option<&str>, compiled_in: &str) -> (String, bool) {
    match stored.map(str::trim).filter(|s| !s.is_empty()) {
        Some(s) => (s.to_string(), false),
        None => (compiled_in.to_string(), true),
    }
}

/// Look up `user` and verify `pass` against that single entry with a
/// constant-time compare (one comparison per request; username lookup is not
/// secret — it is sent in cleartext in the header anyway).
pub fn authenticate(users: &[UserEntry], user: &str, pass: &str) -> Option<Role> {
    users
        .iter()
        .find(|u| u.username == user)
        .filter(|u| constant_time_eq(u.password.as_bytes(), pass.as_bytes()))
        .map(|u| u.role)
}

/// Add a new account. Rejects when the store is full, the username is
/// malformed or duplicate, or the password is empty/over-length.
pub fn add_user(
    users: &mut Vec<UserEntry>,
    username: &str,
    password: &str,
    role: Role,
) -> Result<(), &'static str> {
    if users.len() >= MAX_USERS {
        return Err("user limit reached (max 10)");
    }
    if !valid_username(username) {
        return Err("invalid username (1-32 chars; A-Z a-z 0-9 _ . -)");
    }
    if !valid_password(password) {
        return Err("invalid password (1-128 characters)");
    }
    if users.iter().any(|u| u.username == username) {
        return Err("duplicate username");
    }
    users.push(UserEntry {
        username: username.to_string(),
        password: password.to_string(),
        role,
    });
    Ok(())
}

/// Number of admin accounts remaining after removing `username`.
fn admins_after_delete(users: &[UserEntry], username: &str) -> usize {
    users
        .iter()
        .filter(|u| u.role == Role::Admin && u.username != username)
        .count()
}

/// Delete `username`. `caller` is the authenticated admin performing the
/// delete: an admin never deletes their own account, and the final admin can
/// never be removed (last-admin protection; also covers demotion — there is
/// no role-change endpoint, but the invariant is enforced where a role could
/// effectively drop).
pub fn delete_user(
    users: &mut Vec<UserEntry>,
    caller: &str,
    username: &str,
) -> Result<(), &'static str> {
    if username == caller {
        return Err("cannot delete your own account");
    }
    let Some(pos) = users.iter().position(|u| u.username == username) else {
        return Err("unknown username");
    };
    if users[pos].role == Role::Admin && admins_after_delete(users, username) == 0 {
        return Err("cannot delete the last admin");
    }
    users.remove(pos);
    Ok(())
}

/// Change `username`'s password (used both for a user changing their own
/// password and for an admin resetting someone else's).
pub fn set_password(
    users: &mut Vec<UserEntry>,
    username: &str,
    new_password: &str,
) -> Result<(), &'static str> {
    if !valid_password(new_password) {
        return Err("invalid password (1-128 characters)");
    }
    let Some(u) = users.iter_mut().find(|u| u.username == username) else {
        return Err("unknown username");
    };
    u.password = new_password.to_string();
    Ok(())
}

/// Admin reset of another account's password (same primitive as
/// `set_password`; named for the route that calls it).
pub fn reset_password(
    users: &mut Vec<UserEntry>,
    username: &str,
    new_password: &str,
) -> Result<(), &'static str> {
    set_password(users, username, new_password)
}

/// Migrate the pre-multi-user single credential (`web_user`/`web_pass` NVS
/// keys) as an admin so an upgraded device is never locked out. If the legacy
/// username collides with a seeded default (both eras used `admin`), the
/// legacy password wins for that account — it is the credential the owner
/// actually knows. Returns true when the store changed.
pub fn migrate_legacy(users: &mut Vec<UserEntry>, username: &str, password: &str) -> bool {
    if username.is_empty() || password.is_empty() {
        return false;
    }
    if username.len() > MAX_USERNAME_LEN || password.len() > MAX_PASSWORD_LEN {
        return false;
    }
    match users.iter_mut().find(|u| u.username == username) {
        Some(u) => {
            u.password = password.to_string();
            u.role = Role::Admin;
            true
        }
        None => {
            if users.len() >= MAX_USERS {
                return false;
            }
            users.push(UserEntry {
                username: username.to_string(),
                password: password.to_string(),
                role: Role::Admin,
            });
            true
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn seed_defaults_are_serial_derived_with_correct_roles() {
        let users = seed_defaults("20261201-0001");
        assert_eq!(users.len(), 2);
        assert_eq!(users[0].username, "admin");
        assert_eq!(users[0].password, "admin-20261201-0001");
        assert_eq!(users[0].role, Role::Admin);
        assert_eq!(users[1].username, "user");
        assert_eq!(users[1].password, "user-20261201-0001");
        assert_eq!(users[1].role, Role::User);
        // Both defaults authenticate with the right roles and nothing else.
        assert_eq!(authenticate(&users, "admin", "admin-20261201-0001"), Some(Role::Admin));
        assert_eq!(authenticate(&users, "user", "user-20261201-0001"), Some(Role::User));
        assert_eq!(authenticate(&users, "admin", "wrong"), None);
        assert_eq!(authenticate(&users, "nobody", "x"), None);
    }

    #[test]
    fn add_user_rejects_full_store_duplicates_and_bad_input() {
        let mut users = seed_defaults("S");
        // Fill to the cap.
        for i in 0..(MAX_USERS - 2) {
            assert_eq!(add_user(&mut users, &format!("u{i}"), "pw", Role::User), Ok(()));
        }
        assert_eq!(users.len(), MAX_USERS);
        assert_eq!(
            add_user(&mut users, "extra", "pw", Role::User),
            Err("user limit reached (max 10)")
        );
        // Duplicate username rejected even with room (drop one first).
        users.pop();
        assert_eq!(
            add_user(&mut users, "admin", "pw", Role::User),
            Err("duplicate username")
        );
        assert_eq!(
            add_user(&mut users, "", "pw", Role::User),
            Err("invalid username (1-32 chars; A-Z a-z 0-9 _ . -)")
        );
        assert_eq!(
            add_user(&mut users, &"x".repeat(MAX_USERNAME_LEN + 1), "pw", Role::User),
            Err("invalid username (1-32 chars; A-Z a-z 0-9 _ . -)")
        );
        assert_eq!(
            add_user(&mut users, "u0", "pw", Role::User),
            Err("duplicate username")
        );
        assert_eq!(
            add_user(&mut users, "okname", "", Role::User),
            Err("invalid password (1-128 characters)")
        );
        assert_eq!(
            add_user(&mut users, "okname", &"p".repeat(MAX_PASSWORD_LEN + 1), Role::User),
            Err("invalid password (1-128 characters)")
        );
        assert_eq!(add_user(&mut users, "okname", "pw", Role::User), Ok(()));
        assert_eq!(users.len(), MAX_USERS);
    }

    #[test]
    fn last_admin_and_self_delete_are_protected() {
        let mut users = seed_defaults("S");
        // The only admin cannot be deleted.
        assert_eq!(
            delete_user(&mut users, "admin", "admin"),
            Err("cannot delete your own account")
        );
        let mut users2 = users.clone();
        users2.push(UserEntry {
            username: "helper".to_string(),
            password: "pw".to_string(),
            role: Role::Admin,
        });
        // A second admin can delete the first...
        assert_eq!(delete_user(&mut users2, "helper", "admin"), Ok(()));
        // ...but never themselves as the final admin.
        assert_eq!(
            delete_user(&mut users2, "helper", "helper"),
            Err("cannot delete your own account")
        );
        // The lone remaining admin cannot be deleted by anyone.
        let mut users3 = vec![UserEntry {
            username: "solo".to_string(),
            password: "pw".to_string(),
            role: Role::Admin,
        }];
        assert_eq!(
            delete_user(&mut users3, "someoneelse", "solo"),
            Err("cannot delete the last admin")
        );
        // Deleting an ordinary user while an admin exists is fine.
        assert_eq!(delete_user(&mut users, "admin", "user"), Ok(()));
        assert_eq!(users.len(), 1);
        assert_eq!(delete_user(&mut users, "admin", "ghost"), Err("unknown username"));
    }

    #[test]
    fn password_change_updates_the_named_account_only() {
        let mut users = seed_defaults("S");
        assert_eq!(set_password(&mut users, "user", "newpw"), Ok(()));
        assert_eq!(authenticate(&users, "user", "newpw"), Some(Role::User));
        assert_eq!(authenticate(&users, "user", "user-S"), None);
        // Admin account untouched.
        assert_eq!(authenticate(&users, "admin", "admin-S"), Some(Role::Admin));
        assert_eq!(set_password(&mut users, "ghost", "x"), Err("unknown username"));
        assert_eq!(
            set_password(&mut users, "user", ""),
            Err("invalid password (1-128 characters)")
        );
        assert_eq!(
            set_password(&mut users, "user", &"p".repeat(MAX_PASSWORD_LEN + 1)),
            Err("invalid password (1-128 characters)")
        );
        // Admin reset uses the same primitive through the named wrapper.
        assert_eq!(reset_password(&mut users, "user", "resetpw"), Ok(()));
        assert_eq!(authenticate(&users, "user", "resetpw"), Some(Role::User));
    }

    #[test]
    fn role_round_trips_through_nvs_encoding() {
        assert_eq!(Role::from_u8(Role::Admin.to_u8()), Role::Admin);
        assert_eq!(Role::from_u8(Role::User.to_u8()), Role::User);
        // Unknown bytes fail safe to admin (the more capable role stays gated
        // by the caller being able to authenticate at all).
        assert_eq!(Role::from_u8(7), Role::Admin);
        assert_eq!(Role::parse("admin"), Some(Role::Admin));
        assert_eq!(Role::parse("user"), Some(Role::User));
        assert_eq!(Role::parse("root"), None);
    }

    #[test]
    fn migrate_legacy_preserves_upgraded_devices() {
        // Distinct legacy username: added as a third admin.
        let mut users = seed_defaults("S");
        assert!(migrate_legacy(&mut users, "sean", "housepass"));
        assert_eq!(users.len(), 3);
        assert_eq!(authenticate(&users, "sean", "housepass"), Some(Role::Admin));
        // Colliding legacy username ("admin"): legacy password wins.
        let mut users = seed_defaults("S");
        assert!(migrate_legacy(&mut users, "admin", "start"));
        assert_eq!(users.len(), 2);
        assert_eq!(authenticate(&users, "admin", "start"), Some(Role::Admin));
        assert_eq!(authenticate(&users, "admin", "admin-S"), None);
        // Empty or oversized legacy values are ignored.
        let mut users = seed_defaults("S");
        assert!(!migrate_legacy(&mut users, "", "x"));
        assert!(!migrate_legacy(&mut users, "sean", ""));
        assert!(!migrate_legacy(&mut users, &"x".repeat(MAX_USERNAME_LEN + 1), "pw"));
        assert_eq!(users.len(), 2);
    }

    #[test]
    fn username_charset_excludes_basic_auth_delimiter() {
        let mut users = seed_defaults("S");
        users.pop();
        assert_eq!(
            add_user(&mut users, "bad:name", "pw", Role::User),
            Err("invalid username (1-32 chars; A-Z a-z 0-9 _ . -)")
        );
        assert_eq!(
            add_user(&mut users, "bad name", "pw", Role::User),
            Err("invalid username (1-32 chars; A-Z a-z 0-9 _ . -)")
        );
        assert_eq!(add_user(&mut users, "a.b_c-d", "pw", Role::User), Ok(()));
    }

    #[test]
    fn resolve_serial_provisions_once_and_never_clobbers() {
        // Absent key -> provision the compile-time serial.
        assert_eq!(resolve_serial(None, "S1"), ("S1".to_string(), true));
        // Stored-but-empty (or whitespace-only) -> provision.
        assert_eq!(resolve_serial(Some(""), "S2"), ("S2".to_string(), true));
        assert_eq!(resolve_serial(Some("   "), "S3"), ("S3".to_string(), true));
        // A provisioned serial always wins, unprovisioned.
        assert_eq!(resolve_serial(Some("X"), "S4"), ("X".to_string(), false));
        // Accidental padding is trimmed; interior whitespace is preserved.
        assert_eq!(
            resolve_serial(Some("  20261201-0001  "), "S5"),
            ("20261201-0001".to_string(), false)
        );
        assert_eq!(
            resolve_serial(Some("a b"), "S6"),
            ("a b".to_string(), false)
        );
    }
}
