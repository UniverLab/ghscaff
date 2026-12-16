//! Branch-flow choice: trunk-based (`main` only) or gitflow (`main` + `develop`).
//!
//! UniverLab repositories are trunk-based, so [`Flow::Trunk`] is the default
//! everywhere: no `develop` ref is created and none is protected. Gitflow
//! keeps the legacy `develop` branch for repositories that still need it.

use anyhow::Result;

const TRUNK_LABEL: &str = "Trunk-based (main only)";
const GITFLOW_LABEL: &str = "Gitflow (main + develop)";

/// Which long-lived branch model a repository uses.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, clap::ValueEnum)]
pub enum Flow {
    /// `main` is the only long-lived branch.
    #[default]
    Trunk,
    /// `main` plus a long-lived `develop` branch.
    Gitflow,
}

/// Ask the user which branch flow to use, preselected on trunk-based.
pub fn prompt_choice() -> Result<Flow> {
    let choice = inquire::Select::new("Branch flow:", vec![TRUNK_LABEL, GITFLOW_LABEL])
        .with_starting_cursor(0)
        .prompt()?;
    Ok(from_label(choice))
}

/// Use the `--flow` flag when given, otherwise prompt.
pub fn resolve(flag: Option<Flow>) -> Result<Flow> {
    match flag {
        Some(flow) => Ok(flow),
        None => prompt_choice(),
    }
}

fn from_label(choice: &str) -> Flow {
    if choice == GITFLOW_LABEL {
        Flow::Gitflow
    } else {
        Flow::Trunk
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_is_trunk() {
        assert_eq!(Flow::default(), Flow::Trunk);
    }

    #[test]
    fn from_label_maps_known_labels() {
        assert_eq!(from_label(TRUNK_LABEL), Flow::Trunk);
        assert_eq!(from_label(GITFLOW_LABEL), Flow::Gitflow);
    }

    #[test]
    fn from_label_falls_back_to_trunk() {
        assert_eq!(from_label("unexpected"), Flow::Trunk);
    }

    #[test]
    fn resolve_returns_flag_without_prompting() {
        assert_eq!(resolve(Some(Flow::Gitflow)).unwrap(), Flow::Gitflow);
        assert_eq!(resolve(Some(Flow::Trunk)).unwrap(), Flow::Trunk);
    }

    #[test]
    fn flow_value_parser_accepts_trunk_and_gitflow() {
        use clap::ValueEnum;
        assert!(Flow::value_variants().contains(&Flow::Trunk));
        assert!(Flow::value_variants().contains(&Flow::Gitflow));
        assert_eq!(Flow::from_str("trunk", false).unwrap(), Flow::Trunk);
        assert_eq!(Flow::from_str("gitflow", true).unwrap(), Flow::Gitflow);
    }
}
