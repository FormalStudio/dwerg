//! Where the windows of an app open, which the menu of a window changes for one app at a time.

use std::path::Path;

use toml::{Table, Value};

use crate::{
    Windows,
    windows::is_like,
    write::{NotWritten, write},
};

/// Where the windows of an app open.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Home {
    /// The number of the workspace as for a [rule](crate::Rule::workspace), or none for whichever is in front.
    pub workspace: Option<u32>,
    /// The display, by its connector.
    pub output: String,
}

impl Windows {
    /// Whether a rule for this app alone has its windows open there.
    pub fn is_home(&self, app: &str, home: &Home) -> bool {
        let says = |rule: &&crate::Rule| rule.workspace.is_some() || rule.output.is_some();
        // Without a title, so none of them is for a certain one.
        let last = self.rules_for(app, "").filter(says).last();
        last.is_some_and(|rule| {
            rule.app.as_deref() == Some(app)
                && rule.workspace == home.workspace
                && rule.output.as_deref() == Some(&*home.output)
        })
    }
}

/// What the rules are with the windows of an app at home there, or nowhere.
fn with_home(mut rules: Vec<Value>, app: &str, home: Option<&Home>) -> Vec<Value> {
    let text = |rule: &Value, key| rule.get(key).and_then(Value::as_str).map(ToOwned::to_owned);
    let is_own = |rule: &Value| text(rule, "app").as_deref() == Some(app) && rule.get("title").is_none();
    let Some(home) = home else {
        rules.retain_mut(|rule| {
            if !is_own(rule) {
                return true;
            }
            let Some(rule) = rule.as_table_mut() else { return true };
            let had = [rule.remove("workspace"), rule.remove("output")].iter().any(Option::is_some);
            !had || rule.len() > 1
        });
        return rules;
    };
    // One that comes after it counts more. One for a certain title is an exception that stays one.
    let overrules = |rule: &Value| {
        text(rule, "app").is_some_and(|pattern| is_like(app, &pattern))
            && text(rule, "title").is_none_or(|pattern| is_like("", &pattern))
            && ["workspace", "output"].iter().any(|key| rule.get(key).is_some())
    };
    let last = rules.iter().rposition(|rule| is_own(rule) || overrules(rule)).filter(|at| is_own(&rules[*at]));
    let at = last.unwrap_or_else(|| {
        rules.push(Table::from_iter([("app".to_owned(), Value::from(app))]).into());
        rules.len() - 1
    });
    if let Some(rule) = rules[at].as_table_mut() {
        rule.insert("output".into(), home.output.clone().into());
        match home.workspace {
            Some(workspace) => drop(rule.insert("workspace".into(), i64::from(workspace).into())),
            None => drop(rule.remove("workspace")),
        }
    }
    rules
}

/// Has the user's file say that the windows of an app open there, or nothing of where they do.
pub fn write_home(file: &Path, app: &str, home: Option<&Home>) -> Result<(), NotWritten> {
    let change = |said: Option<Value>| {
        let rules = if let Some(Value::Array(rules)) = said { rules } else { Vec::new() };
        let rules = with_home(rules, app, home);
        (!rules.is_empty() || crate::read::inherited(file, "windows.rule").is_some()).then_some(Value::Array(rules))
    };
    write(file, "windows.rule", change).map(drop)
}

#[cfg(test)]
mod tests {
    use std::fs;

    use super::*;
    use crate::read_settings;

    fn home(workspace: Option<u32>) -> Home {
        Home { workspace, output: "DP-1".into() }
    }

    #[test]
    fn only_the_home_of_the_app_changes_in_the_file() {
        for (before, to, after) in [
            ("", Some(3), "[[windows.rule]]\napp = \"a\"\noutput = \"DP-1\"\nworkspace = 3\n"),
            (
                "# Mine\n[[windows.rule]]\napp = \"a\" # this\nwidth = 300\nworkspace = 1\n",
                Some(3),
                "# Mine\n[[windows.rule]]\napp = \"a\" # this\nwidth = 300\nworkspace = 3\noutput = \"DP-1\"\n",
            ),
            (
                "[[windows.rule]]\napp = \"a\"\n\n[[windows.rule]]\napp = \"*\"\nworkspace = 2\n",
                None,
                "[[windows.rule]]\napp = \"a\"\n\n[[windows.rule]]\napp = \"*\"\nworkspace = 2\n\n[[windows.rule]]\n\
                 app = \"a\"\noutput = \"DP-1\"\n",
            ),
            (
                "[[windows.rule]]\napp = \"a\"\nworkspace = 1\n\n[[windows.rule]]\napp = \"a\"\ntitle = \"x\"\n\
                 workspace = 2\n",
                Some(3),
                "[[windows.rule]]\napp = \"a\"\nworkspace = 3\noutput = \"DP-1\"\n\n[[windows.rule]]\napp = \"a\"\n\
                 title = \"x\"\nworkspace = 2\n",
            ),
            (
                "[[windows.rule]]\napp = \"a\"\nworkspace = 1\n",
                None,
                "[[windows.rule]]\napp = \"a\"\noutput = \"DP-1\"\n",
            ),
        ] {
            let dir = tempfile::tempdir().unwrap();
            let file = dir.path().join("settings.toml");
            fs::write(&file, before).unwrap();
            let is_home = |home: &Home| read_settings(&file, None).0.windows.is_home("a", home);
            assert!(!is_home(&home(to)), "{before}");
            write_home(&file, "a", Some(&home(to))).unwrap();
            assert_eq!(fs::read_to_string(&file).unwrap(), after);
            assert!(is_home(&home(to)) && !is_home(&home(Some(9))), "{before}");
            write_home(&file, "a", None).unwrap();
            assert!(!is_home(&home(to)), "{before}");
            let is_empty = fs::read_to_string(&file).unwrap().trim().is_empty();
            assert_eq!(is_empty, !["width", "*", "title"].iter().any(|kept| before.contains(kept)), "{before}");
        }
    }

    #[test]
    fn the_last_rule_for_the_app_alone_says_where_its_home_is() {
        let own = "{ app = 'a', output = 'DP-1', workspace = 3 }";
        for (rules, is) in [
            (own.to_owned(), true),
            (format!("{own}, {{ app = 'a', title = 'x', workspace = 1 }}"), true),
            (format!("{own}, {{ app = 'a', on-top = true }}"), true),
            (format!("{own}, {{ app = '*', workspace = 1 }}"), false),
            (format!("{own}, {{ app = 'a', title = '*', workspace = 1 }}"), false),
            (own.replace("'a'", "'*'"), false),
            (own.replace("DP-1", "DP-2"), false),
        ] {
            let dir = tempfile::tempdir().unwrap();
            let file = dir.path().join("settings.toml");
            fs::write(&file, format!("windows.rule = [{rules}]")).unwrap();
            assert_eq!(read_settings(&file, None).0.windows.is_home("a", &home(Some(3))), is, "{rules}");
        }
    }

    #[test]
    fn what_else_the_rules_say_of_the_app_stays() {
        let text = "[[windows.rule]]\napp = \"a\"\non-top = true\nworkspace = 1\n\n[[windows.rule]]\napp = \"a\"\n\
                    title = \"x\"\nworkspace = 2\n\n[[windows.rule]]\napp = \"a\"\noutput = \"DP-2\"\n\n\
                    [[windows.rule]]\napp = \"a\"\n";
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("settings.toml");
        fs::write(&file, text).unwrap();
        write_home(&file, "a", None).unwrap();
        let after = "[[windows.rule]]\napp = \"a\"\non-top = true\n\n[[windows.rule]]\napp = \"a\"\ntitle = \"x\"\nworkspace = 2\n\n\
                     [[windows.rule]]\napp = \"a\"\n";
        assert_eq!(fs::read_to_string(&file).unwrap().trim(), after.trim());
        // Without any left, the file says nothing of rules.
        for nothing in ["", "windows.rule = [{ app = \"a\", workspace = 1 }]\n"] {
            fs::write(&file, nothing).unwrap();
            write_home(&file, "a", None).unwrap();
            assert_eq!(fs::read_to_string(&file).unwrap(), "");
        }
    }
}
