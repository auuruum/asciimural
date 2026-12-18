//! Windows: this copy's folder at the end of the per-user `Path`
//! (`HKCU\Environment`). Policy only; the registry is behind [`Environment`]
//! so it can be exercised on every OS without a real user environment.

use std::io;

use super::windows_path::{self, MAX_UNITS};
use super::{Reach, State};

/// The per-user `Path` value as stored, never expanded.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum UserPath {
    Missing,
    /// `expand` is `REG_EXPAND_SZ` rather than `REG_SZ`.
    Text {
        expand: bool,
        text: String,
    },
    /// Another value type, or text Windows can't round-trip.
    Unusual,
}

/// What asciimural added: the exact segment, and whether the `Path` value
/// itself was created for it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Owned {
    pub segment: String,
    pub created: bool,
}

pub trait Environment {
    fn user_path(&self) -> io::Result<UserPath>;
    /// Write the per-user `Path` as `(expand, text)`, or delete it (`None`).
    fn write_user_path(&mut self, value: Option<(bool, &str)>) -> io::Result<()>;
    /// The machine-wide `Path`, read only.
    fn machine_path(&self) -> io::Result<String>;
    fn owned(&self) -> io::Result<Option<Owned>>;
    fn write_owned(&mut self, owned: Option<&Owned>) -> io::Result<()>;
    /// `%VARIABLE%`s expanded as a new terminal would see them.
    fn expand(&self, text: &str) -> String;
    /// This process's `PATH`, as inherited when it started.
    fn process_path(&self) -> String;
    /// Whether `folder` holds an `asciimural.exe`.
    fn has_exe(&self, folder: &str) -> bool;
    /// Tell running programs that the environment changed.
    fn announce(&mut self) {}
}

pub struct WindowsCli {
    folder: String,
}

const NEW_TERMINAL: &str = "Added to the end of your user PATH. Open a new terminal to use it.";

impl WindowsCli {
    /// `folder` is the folder that holds this copy's executable.
    pub fn new(folder: &str) -> Self {
        Self {
            folder: folder.to_owned(),
        }
    }

    pub fn state(&self, env: &impl Environment) -> io::Result<State> {
        let user = env.user_path()?;
        let text = match &user {
            UserPath::Missing => Some(""),
            UserPath::Text { text, .. } => Some(text.as_str()),
            UserPath::Unusual => None,
        };
        let expand = |s: &str| env.expand(s);
        if let Some(owned) = env.owned()? {
            let Some(text) = text else {
                return Ok(State::Changed(
                    "Your user PATH is no longer plain text, so asciimural leaves it alone. Fix it in Environment Variables."
                        .into(),
                ));
            };
            let exact = windows_path::segments(text)
                .into_iter()
                .filter(|r| text[r.clone()] == owned.segment)
                .count();
            let similar = windows_path::matches(text, &owned.segment, &expand).len();
            match (exact, similar) {
                // Removed outside asciimural: no longer ours.
                (0, 0) => {}
                (1, 1) if same(&owned.segment, &self.folder) => {
                    return Ok(State::On(self.reach(env, text)?));
                }
                (1, 1) if env.has_exe(&owned.segment) => {
                    return Ok(State::Foreign(owned.segment));
                }
                (1, 1) => return Ok(State::Stale),
                _ => {
                    return Ok(State::Changed(format!(
                        "{} is on your user PATH more than once or was edited, so asciimural leaves it alone. Keep one unchanged entry, or remove them all, in Environment Variables.",
                        owned.segment
                    )));
                }
            }
        }
        let machine = env.machine_path()?;
        if text.is_some_and(|t| !windows_path::matches(t, &self.folder, &expand).is_empty())
            || !windows_path::matches(&machine, &self.folder, &expand).is_empty()
        {
            return Ok(State::Present);
        }
        let Some(text) = text else {
            return Ok(State::Unavailable(
                "Your user PATH isn't plain text, so asciimural leaves it alone.".into(),
            ));
        };
        if self.folder.contains([';', '%', '"']) {
            return Ok(State::Unavailable(
                "This copy's folder name contains ; % or \", which PATH can't hold safely. Move asciimural to another folder."
                    .into(),
            ));
        }
        let added = windows_path::append(text, &self.folder);
        if added.encode_utf16().count() > MAX_UNITS
            || env.expand(&added).encode_utf16().count() > MAX_UNITS
        {
            return Ok(State::Unavailable(
                "Your user PATH is near Windows' 32,767-character limit. Shorten it first.".into(),
            ));
        }
        Ok(State::Off(
            "Turning this on adds this copy's folder to the end of your user PATH.".into(),
        ))
    }

    fn reach(&self, env: &impl Environment, user: &str) -> io::Result<Reach> {
        // New terminals see the machine PATH, then the user's.
        let path = format!("{};{}", env.machine_path()?, user);
        for range in windows_path::segments(&path) {
            let segment = env.expand(&path[range]);
            if segment.is_empty() {
                continue;
            }
            if same(&segment, &self.folder) {
                break;
            }
            if env.has_exe(&segment) {
                return Ok(Reach::Shadowed(format!(
                    "{}\\asciimural.exe",
                    segment.trim_matches('"').trim_end_matches('\\')
                )));
            }
        }
        let process = env.process_path();
        Ok(
            if windows_path::matches(&process, &self.folder, &|s| s.to_owned()).is_empty() {
                Reach::NewTerminal(NEW_TERMINAL.into())
            } else {
                Reach::Ready
            },
        )
    }

    /// Turn it on or off. Returns what happened, in one sentence.
    pub fn set(&self, env: &mut impl Environment, on: bool) -> io::Result<String> {
        match (self.state(env)?, on) {
            (state @ (State::On(_) | State::Present), true) => Ok(state.hint()),
            (State::Off(_), true) => self.add(env),
            (State::On(_) | State::Stale, false) => self.remove(env),
            (State::Off(_) | State::Present | State::Unavailable(_), false) => {
                Ok("Nothing to remove: asciimural hasn't set this up.".into())
            }
            (state, _) => Err(io::Error::other(state.hint())),
        }
    }

    /// Unlike an explicit user removal, Setup never clears stale entries
    /// that belonged to a different executable.
    pub fn remove_current(&self, env: &mut impl Environment) -> io::Result<()> {
        if matches!(self.state(env)?, State::On(_)) {
            self.remove(env)?;
        }
        Ok(())
    }

    fn add(&self, env: &mut impl Environment) -> io::Result<String> {
        let (expand, before, created) = match env.user_path()? {
            UserPath::Text { expand, text } => (expand, text, false),
            UserPath::Missing => (true, String::new(), true),
            UserPath::Unusual => return Err(io::Error::other("the user PATH changed; try again")),
        };
        let added = windows_path::append(&before, &self.folder);
        env.write_user_path(Some((expand, &added)))?;
        let owned = Owned {
            segment: self.folder.clone(),
            created,
        };
        if let Err(e) = env.write_owned(Some(&owned)) {
            // Undo this attempt, unless someone changed PATH meanwhile.
            let ours = UserPath::Text {
                expand,
                text: added,
            };
            if env.user_path().is_ok_and(|now| now == ours) {
                let _ = env.write_user_path((!created).then_some((expand, before.as_str())));
            }
            return Err(e);
        }
        env.announce();
        Ok(NEW_TERMINAL.into())
    }

    fn remove(&self, env: &mut impl Environment) -> io::Result<String> {
        let owned = env
            .owned()?
            .ok_or_else(|| io::Error::other("the setup disappeared; nothing was changed"))?;
        let UserPath::Text { expand, text } = env.user_path()? else {
            return Err(io::Error::other("the user PATH changed; try again"));
        };
        let range = windows_path::segments(&text)
            .into_iter()
            .find(|r| text[r.clone()] == owned.segment)
            .ok_or_else(|| io::Error::other("the user PATH changed; try again"))?;
        let left = windows_path::remove(&text, range);
        if left.is_empty() && owned.created {
            env.write_user_path(None)?;
        } else {
            env.write_user_path(Some((expand, &left)))?;
        }
        env.write_owned(None)?;
        env.announce();
        Ok("Removed this copy's folder from your user PATH.".into())
    }
}

fn same(a: &str, b: &str) -> bool {
    windows_path::key(a) == windows_path::key(b)
}

#[cfg(test)]
mod tests {
    use super::*;

    const OURS: &str = r"C:\Users\Zoë\AppData\Local\Programs\asciimural 日本";
    const OTHER: &str = r"D:\Portable\asciimural";

    #[derive(Clone)]
    struct Fake {
        user: UserPath,
        machine: String,
        owned: Option<Owned>,
        process: String,
        exes: Vec<String>,
        deny_path: bool,
        deny_owned: bool,
        announced: usize,
    }

    impl Fake {
        fn new(user: UserPath) -> Self {
            Fake {
                user,
                machine: r"%SystemRoot%\system32;%SystemRoot%".into(),
                owned: None,
                process: r"C:\Windows\system32".into(),
                exes: vec![OURS.into()],
                deny_path: false,
                deny_owned: false,
                announced: 0,
            }
        }

        fn text(text: &str) -> Self {
            Self::new(UserPath::Text {
                expand: true,
                text: text.into(),
            })
        }

        fn path(&self) -> &str {
            match &self.user {
                UserPath::Text { text, .. } => text,
                other => panic!("{other:?}"),
            }
        }
    }

    impl Environment for Fake {
        fn user_path(&self) -> io::Result<UserPath> {
            Ok(self.user.clone())
        }
        fn write_user_path(&mut self, value: Option<(bool, &str)>) -> io::Result<()> {
            if self.deny_path {
                return Err(io::ErrorKind::PermissionDenied.into());
            }
            self.user = match value {
                Some((expand, text)) => UserPath::Text {
                    expand,
                    text: text.into(),
                },
                None => UserPath::Missing,
            };
            Ok(())
        }
        fn machine_path(&self) -> io::Result<String> {
            Ok(self.machine.clone())
        }
        fn owned(&self) -> io::Result<Option<Owned>> {
            Ok(self.owned.clone())
        }
        fn write_owned(&mut self, owned: Option<&Owned>) -> io::Result<()> {
            if self.deny_owned {
                return Err(io::ErrorKind::PermissionDenied.into());
            }
            self.owned = owned.cloned();
            Ok(())
        }
        fn expand(&self, text: &str) -> String {
            text.replace("%LOCALAPPDATA%", r"C:\Users\Zoë\AppData\Local")
                .replace("%SystemRoot%", r"C:\Windows")
        }
        fn process_path(&self) -> String {
            self.process.clone()
        }
        fn has_exe(&self, folder: &str) -> bool {
            self.exes
                .iter()
                .any(|e| windows_path::key(e) == windows_path::key(folder))
        }
        fn announce(&mut self) {
            self.announced += 1;
        }
    }

    fn cli() -> WindowsCli {
        WindowsCli::new(OURS)
    }

    #[test]
    fn adding_and_removing_restores_the_exact_value_and_type() {
        for (expand, text) in [
            (true, r"%USERPROFILE%\bin;;C:\Tools;"),
            (false, r#"C:\Tools;"C:\semi;colon""#),
            (true, ""),
        ] {
            let mut env = Fake::new(UserPath::Text {
                expand,
                text: text.into(),
            });
            assert!(matches!(cli().state(&env).unwrap(), State::Off(_)));
            cli().set(&mut env, true).unwrap();
            assert_eq!(
                env.user,
                UserPath::Text {
                    expand,
                    text: windows_path::append(text, OURS)
                }
            );
            assert_eq!(
                cli().state(&env).unwrap(),
                State::On(Reach::NewTerminal(NEW_TERMINAL.into()))
            );
            // Repeating is harmless.
            cli().set(&mut env, true).unwrap();
            assert_eq!(env.path(), windows_path::append(text, OURS));
            cli().set(&mut env, false).unwrap();
            assert_eq!(
                env.user,
                UserPath::Text {
                    expand,
                    text: text.into()
                }
            );
            assert_eq!(env.owned, None);
            assert!(matches!(cli().state(&env).unwrap(), State::Off(_)));
            cli().set(&mut env, false).unwrap();
            assert_eq!(env.path(), text);
            assert_eq!(env.announced, 2);
        }
    }

    #[test]
    fn a_missing_value_is_created_as_expandable_and_deleted_again() {
        let mut env = Fake::new(UserPath::Missing);
        cli().set(&mut env, true).unwrap();
        assert_eq!(
            env.user,
            UserPath::Text {
                expand: true,
                text: OURS.into()
            }
        );
        assert!(env.owned.as_ref().unwrap().created);
        cli().set(&mut env, false).unwrap();
        assert_eq!(env.user, UserPath::Missing);
        // A value that existed, even empty, is never deleted.
        let mut env = Fake::text("");
        cli().set(&mut env, true).unwrap();
        cli().set(&mut env, false).unwrap();
        assert_eq!(env.path(), "");
    }

    #[test]
    fn entries_already_on_path_are_never_claimed() {
        for env in [
            Fake::text(r"C:\A;%LOCALAPPDATA%\Programs\asciimural 日本\"),
            Fake::text(&OURS.to_uppercase()),
            {
                let mut env = Fake::text(r"C:\A");
                env.machine.push_str(&format!(";{OURS}"));
                env
            },
        ] {
            let mut env = env;
            let before = env.user.clone();
            assert_eq!(cli().state(&env).unwrap(), State::Present);
            cli().set(&mut env, true).unwrap();
            cli().set(&mut env, false).unwrap();
            assert_eq!(env.user, before);
            assert_eq!(env.owned, None);
            assert_eq!(env.announced, 0);
        }
    }

    #[test]
    fn removal_keeps_edits_made_after_adding() {
        let mut env = Fake::text(r"C:\A;;%X%\bin");
        cli().set(&mut env, true).unwrap();
        // The user moves our entry first and adds their own.
        env.user = UserPath::Text {
            expand: true,
            text: format!(r"{OURS};C:\A;;%X%\bin;D:\New;"),
        };
        cli().set(&mut env, false).unwrap();
        assert_eq!(env.path(), r"C:\A;;%X%\bin;D:\New;");
    }

    #[test]
    fn duplicates_and_replacements_are_left_alone() {
        for edited in [
            // Pasted twice.
            format!(r"C:\A;{OURS};{OURS}"),
            // Retyped through a variable.
            r"C:\A;%LOCALAPPDATA%\Programs\asciimural 日本".to_owned(),
            // Ours, plus the same folder spelled differently.
            format!(r"{OURS};{}\", OURS.to_lowercase()),
        ] {
            let mut env = Fake::text(r"C:\A");
            cli().set(&mut env, true).unwrap();
            env.user = UserPath::Text {
                expand: true,
                text: edited.clone(),
            };
            let state = cli().state(&env).unwrap();
            assert!(matches!(state, State::Changed(_)), "{edited}: {state:?}");
            assert!(state.owned() && !state.changeable());
            assert!(cli().set(&mut env, false).is_err());
            assert!(cli().set(&mut env, true).is_err());
            assert_eq!(env.path(), edited);
            assert!(env.owned.is_some());
        }
        // An unusual value type after adding: nothing is touched either.
        let mut env = Fake::text(r"C:\A");
        cli().set(&mut env, true).unwrap();
        env.user = UserPath::Unusual;
        assert!(matches!(cli().state(&env).unwrap(), State::Changed(_)));
        assert!(cli().set(&mut env, false).is_err());
    }

    #[test]
    fn an_entry_removed_outside_is_released() {
        let mut env = Fake::text(r"C:\A");
        cli().set(&mut env, true).unwrap();
        env.user = UserPath::Text {
            expand: true,
            text: r"C:\A;D:\Mine".into(),
        };
        assert!(matches!(cli().state(&env).unwrap(), State::Off(_)));
        cli().set(&mut env, false).unwrap();
        assert_eq!(env.path(), r"C:\A;D:\Mine");
        cli().set(&mut env, true).unwrap();
        assert_eq!(env.path(), format!(r"C:\A;D:\Mine;{OURS}"));
    }

    #[test]
    fn another_copys_entry_is_foreign_until_it_is_gone() {
        let mut env = Fake::text(&format!(r"C:\A;{OTHER}"));
        env.owned = Some(Owned {
            segment: OTHER.into(),
            created: false,
        });
        env.exes.push(OTHER.into());
        assert_eq!(cli().state(&env).unwrap(), State::Foreign(OTHER.into()));
        assert!(cli().set(&mut env, true).is_err());
        assert!(cli().set(&mut env, false).is_err());
        assert_eq!(env.path(), format!(r"C:\A;{OTHER}"));
        // That copy was deleted: its leftover can be removed from here.
        env.exes.pop();
        assert_eq!(cli().state(&env).unwrap(), State::Stale);
        assert!(cli().set(&mut env, true).is_err());
        cli().set(&mut env, false).unwrap();
        assert_eq!(env.path(), r"C:\A");
        assert_eq!(env.owned, None);
    }

    #[test]
    fn uninstall_removes_only_the_current_copy_even_if_another_is_stale() {
        let mut env = Fake::text(r"C:\My Tools");
        let other = WindowsCli::new(OTHER);
        other.set(&mut env, true).unwrap();
        assert_eq!(cli().state(&env).unwrap(), State::Stale);
        cli().remove_current(&mut env).unwrap();
        assert_eq!(env.path(), format!(r"C:\My Tools;{OTHER}"));
        assert_eq!(env.owned.as_ref().unwrap().segment, OTHER);
        other.remove_current(&mut env).unwrap();
        assert_eq!(env.path(), r"C:\My Tools");
        assert!(env.owned.is_none());
    }

    #[test]
    fn permission_failures_change_nothing() {
        let mut env = Fake::text(r"C:\A");
        env.deny_path = true;
        let error = cli().set(&mut env, true).unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::PermissionDenied);
        assert_eq!((env.path(), &env.owned), (r"C:\A", &None));
        // The record can't be written: the PATH change is undone.
        let mut env = Fake::text(r"C:\A");
        env.deny_owned = true;
        assert!(cli().set(&mut env, true).is_err());
        assert_eq!((env.path(), &env.owned), (r"C:\A", &None));
        // Removal denied: still owned and in place.
        let mut env = Fake::text(r"C:\A");
        cli().set(&mut env, true).unwrap();
        env.deny_path = true;
        assert!(cli().set(&mut env, false).is_err());
        assert!(cli().state(&env).unwrap().owned());
    }

    #[test]
    fn unsafe_folders_and_long_values_are_refused() {
        for folder in [r"C:\a;b", r"C:\100%\x", r"C:\%TEMP%"] {
            let mut env = Fake::text(r"C:\A");
            let state = WindowsCli::new(folder).state(&env).unwrap();
            assert!(matches!(state, State::Unavailable(_)), "{folder}");
            assert!(WindowsCli::new(folder).set(&mut env, true).is_err());
            assert_eq!(env.path(), r"C:\A");
        }
        // A long value that still fits is kept whole; one that wouldn't fit is refused.
        let fits = "é".repeat(MAX_UNITS - OURS.encode_utf16().count() - 1);
        let mut env = Fake::text(&fits);
        cli().set(&mut env, true).unwrap();
        cli().set(&mut env, false).unwrap();
        assert_eq!(env.path(), fits);
        let mut env = Fake::text(&format!("{fits}x"));
        assert!(matches!(cli().state(&env).unwrap(), State::Unavailable(_)));
        assert!(cli().set(&mut env, true).is_err());
        let mut env = Fake::new(UserPath::Unusual);
        assert!(matches!(cli().state(&env).unwrap(), State::Unavailable(_)));
        assert!(cli().set(&mut env, true).is_err());
    }

    #[test]
    fn reach_reports_this_process_and_programs_that_come_first() {
        let mut env = Fake::text(r"C:\A");
        cli().set(&mut env, true).unwrap();
        env.process = format!(r"C:\Windows;{OURS}");
        assert_eq!(cli().state(&env).unwrap(), State::On(Reach::Ready));
        env.exes.push(r"C:\Windows".into());
        assert_eq!(
            cli().state(&env).unwrap(),
            State::On(Reach::Shadowed(r"C:\Windows\asciimural.exe".into()))
        );
    }
}
