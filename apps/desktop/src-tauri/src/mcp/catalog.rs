use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
// Shared with the stdio binary, which advertises these instructions.
#[allow(dead_code)]
pub const INSTRUCTIONS: &str = "Knov shares a minimized summary of this user's computer activity, only within scopes they approved. Call get_capabilities first. A wider time range or a new scope needs the user's approval in the Knov app.";
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Scope {
    Profile,
    Projects,
    RecentActivity,
    Search,
    RawActivity,
}
impl Scope {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Profile => "profile",
            Self::Projects => "projects",
            Self::RecentActivity => "recent_activity",
            Self::Search => "search",
            Self::RawActivity => "raw_activity",
        }
    }
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub enum Range {
    #[serde(rename = "1h")]
    H1,
    #[serde(rename = "24h")]
    H24,
    #[serde(rename = "7d")]
    D7,
    #[serde(rename = "30d")]
    D30,
}
impl Range {
    pub fn seconds(self) -> i64 {
        match self {
            Self::H1 => 3600,
            Self::H24 => 86400,
            Self::D7 => 604800,
            Self::D30 => 2592000,
        }
    }
    pub fn as_str(self) -> &'static str {
        match self {
            Self::H1 => "1h",
            Self::H24 => "24h",
            Self::D7 => "7d",
            Self::D30 => "30d",
        }
    }
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ToolName {
    GetCapabilities,
    GetProfile,
    GetProjects,
    GetRecentActivity,
    SearchContext,
    GetRawActivity,
}
impl ToolName {
    pub const ALL: [Self; 6] = [
        Self::GetCapabilities,
        Self::GetProfile,
        Self::GetProjects,
        Self::GetRecentActivity,
        Self::SearchContext,
        Self::GetRawActivity,
    ];
    pub fn as_str(self) -> &'static str {
        match self {
            Self::GetCapabilities => "get_capabilities",
            Self::GetProfile => "get_profile",
            Self::GetProjects => "get_projects",
            Self::GetRecentActivity => "get_recent_activity",
            Self::SearchContext => "search_context",
            Self::GetRawActivity => "get_raw_activity",
        }
    }
    pub fn parse(name: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|tool| tool.as_str() == name)
    }
    pub fn scope(self) -> Option<Scope> {
        match self {
            Self::GetCapabilities => None,
            Self::GetProfile => Some(Scope::Profile),
            Self::GetProjects => Some(Scope::Projects),
            Self::GetRecentActivity => Some(Scope::RecentActivity),
            Self::SearchContext => Some(Scope::Search),
            Self::GetRawActivity => Some(Scope::RawActivity),
        }
    }
}
#[derive(Debug, Clone)]
pub struct ToolArguments {
    pub range: Option<Range>,
    pub query: Option<String>,
    pub limit: usize,
}
pub fn parse_arguments(tool: ToolName, value: &Value) -> Result<ToolArguments, String> {
    let object = value.as_object().ok_or("Arguments must be an object")?;
    let ranged = matches!(
        tool,
        ToolName::GetRecentActivity | ToolName::SearchContext | ToolName::GetRawActivity
    );
    for key in object.keys() {
        if !(ranged && key == "range"
            || tool == ToolName::SearchContext && key == "query"
            || tool == ToolName::GetRawActivity && key == "limit")
        {
            return Err("Unknown argument".into());
        }
    }
    let range = if ranged {
        let range: Range =
            serde_json::from_value(object.get("range").cloned().ok_or("Missing range")?)
                .map_err(|_| "Invalid range")?;
        if (tool == ToolName::GetRawActivity && range > Range::H24)
            || (tool != ToolName::GetRawActivity && range == Range::H1)
        {
            return Err("Unsupported range".into());
        }
        Some(range)
    } else {
        None
    };
    let query = if tool == ToolName::SearchContext {
        let query = object
            .get("query")
            .and_then(Value::as_str)
            .ok_or("Missing query")?
            .trim();
        if !(2..=200).contains(&query.chars().count()) {
            return Err("Query must contain 2 to 200 characters".into());
        }
        Some(query.into())
    } else {
        None
    };
    let limit = match object.get("limit") {
        Some(v) => v
            .as_u64()
            .filter(|n| (1..=200).contains(n))
            .ok_or("Invalid limit")? as usize,
        None => 100,
    };
    Ok(ToolArguments {
        range,
        query,
        limit,
    })
}
#[allow(dead_code)] // The stdio binary serves the catalog locally.
pub fn tools() -> Vec<Value> {
    ToolName::ALL
        .into_iter()
        .map(|tool| {
            let mut properties = json!({});
            let mut required = Vec::new();
            if matches!(
                tool,
                ToolName::GetRecentActivity | ToolName::SearchContext | ToolName::GetRawActivity
            ) {
                let ranges = if tool == ToolName::GetRawActivity {
                    vec!["1h", "24h"]
                } else {
                    vec!["24h", "7d", "30d"]
                };
                properties["range"] = json!({"type":"string", "enum":ranges});
                required.push("range");
            }
            if tool == ToolName::SearchContext {
                properties["query"] = json!({"type":"string", "minLength":2, "maxLength":200});
                required.push("query");
            }
            if tool == ToolName::GetRawActivity {
                properties["limit"] =
                    json!({"type":"integer", "minimum":1, "maximum":200, "default":100});
            }
            json!({
                "name":tool.as_str(),
                "description":tool.as_str().replace('_', " "),
                "inputSchema": {
                    "type":"object", "properties":properties,
                    "required":required, "additionalProperties":false
                }
            })
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn validates_tool_ranges_and_unknown_fields() {
        assert!(parse_arguments(ToolName::GetRawActivity, &json!({"range":"7d"})).is_err());
        assert!(parse_arguments(ToolName::GetRecentActivity, &json!({"range":"1h"})).is_err());
        assert!(parse_arguments(ToolName::GetProfile, &json!({"range":"7d"})).is_err());
        assert!(
            parse_arguments(ToolName::SearchContext, &json!({"range":"7d","query":"a"})).is_err()
        );
        assert_eq!(
            parse_arguments(ToolName::GetRawActivity, &json!({"range":"1h"}))
                .unwrap()
                .limit,
            100
        );
        assert!(
            parse_arguments(ToolName::GetRawActivity, &json!({"range":"1h","limit":201})).is_err()
        );
        assert!(parse_arguments(
            ToolName::SearchContext,
            &json!({"range":"7d","query":"context"})
        )
        .is_ok());
        assert_eq!(tools().len(), 6);
    }
}
