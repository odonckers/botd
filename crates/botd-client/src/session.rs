//! Pick a profile and model against the live project's settings before
//! registering the project. Model availability is up to the harness.
use botd_config::value::{ModelRef, Scalar};
use botd_domain::{ModelId, ModelSelection, ProfileId};
use botd_protocol::ServerInfo;
use std::str::FromStr;

/// An explicit profile and model for one operator-created session.
/// Omit the choice to take all defaults from the server.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SessionModel {
    profile: ProfileId,
    model: ModelId,
}

impl FromStr for SessionModel {
    type Err = &'static str;

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        const EXPECTED: &str = "expected profile/model";
        let parsed = ModelRef::parse_str(value).map_err(|_| EXPECTED)?;
        let (profile, model) = parsed.parts().ok_or(EXPECTED)?;
        if value.chars().any(char::is_control) || profile.trim() != profile || model.trim() != model
        {
            return Err(EXPECTED);
        }
        Ok(Self {
            profile: ProfileId(profile.into()),
            model: ModelId(model.into()),
        })
    }
}

impl SessionModel {
    /// Resolve an explicit choice against the server that will run it.
    /// Options for a different profile or model must stay with that model.
    pub fn resolve(self, server: &ServerInfo) -> Result<(ProfileId, ModelSelection), &'static str> {
        if !server.profiles.iter().any(|p| p.profile == self.profile) {
            return Err("profile unavailable on the server. Check `botd status`");
        }
        let defaults = &server.defaults;
        let selection = if defaults.profile.as_ref() == Some(&self.profile)
            && defaults.model.model == self.model
        {
            defaults.model.clone()
        } else {
            ModelSelection {
                model: self.model,
                options: std::collections::BTreeMap::new(),
            }
        };
        Ok((self.profile, selection))
    }
}
