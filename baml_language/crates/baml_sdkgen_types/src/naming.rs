use std::{
    borrow::Cow,
    collections::{HashMap, HashSet},
};

use crate::NamingConvention;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Case {
    Snake,
    UpperCamel,
    LowerCamel,
}

impl Case {
    pub fn admits(self, name: &str) -> bool {
        if !name.chars().all(|ch| ch == '_' || ch.is_alphanumeric()) {
            return false;
        }
        let core = name.trim_matches('_');
        if core.contains("__") {
            return false;
        }
        match self {
            Self::Snake => !core.chars().any(char::is_uppercase),
            Self::UpperCamel => {
                let chars: Vec<char> = core.chars().collect();
                chars.first().is_none_or(|first| !first.is_lowercase())
                    && !chars.windows(2).any(|pair| {
                        let [left, right] = [pair[0], pair[1]];
                        has_case(left) && right == '_' || left == '_' && has_case(right)
                    })
            }
            Self::LowerCamel => {
                let chars: Vec<char> = core.chars().collect();
                chars.first().is_none_or(|first| !first.is_uppercase())
                    && !chars.windows(2).any(|pair| {
                        let [left, right] = [pair[0], pair[1]];
                        has_case(left) && right == '_' || left == '_' && has_case(right)
                    })
            }
        }
    }

    pub fn apply(self, name: &str) -> Cow<'_, str> {
        if self.admits(name) {
            return Cow::Borrowed(name);
        }
        let body = name.trim_start_matches('_');
        let prefix = &name[..name.len() - body.len()];
        let words = words(body);
        if words.is_empty() {
            return Cow::Borrowed(name);
        }
        let mut out = String::with_capacity(name.len() + words.len());
        out.push_str(prefix);
        for (index, word) in words.iter().enumerate() {
            match self {
                Self::Snake => {
                    if index > 0 {
                        out.push('_');
                    }
                    out.extend(word.chars().flat_map(char::to_lowercase));
                }
                Self::UpperCamel => {
                    let canonical = known_word(word);
                    let mut chars = canonical.unwrap_or(word).chars();
                    if let Some(first) = chars.next() {
                        out.extend(first.to_uppercase());
                        match canonical {
                            Some(_) => out.extend(chars),
                            None => out.extend(chars.flat_map(char::to_lowercase)),
                        }
                    }
                }
                Self::LowerCamel => {
                    if index == 0 {
                        out.extend(word.chars().flat_map(char::to_lowercase));
                    } else {
                        let canonical = known_word(word);
                        let mut chars = canonical.unwrap_or(word).chars();
                        if let Some(first) = chars.next() {
                            out.extend(first.to_uppercase());
                            match canonical {
                                Some(_) => out.extend(chars),
                                None => out.extend(chars.flat_map(char::to_lowercase)),
                            }
                        }
                    }
                }
            }
        }
        Cow::Owned(out)
    }
}

/// Validates a single bridge identifier supplied via `@baml.bridge.Export(name = "...")`.
pub fn is_valid_bridge_identifier(name: &str) -> bool {
    let mut chars = name.chars();
    let Some(first) = chars.next() else {
        return false;
    };
    (first.is_ascii_alphabetic() || first == '_')
        && chars.all(|ch| ch.is_ascii_alphanumeric() || ch == '_')
}

impl NamingConvention {
    pub fn spell(self, name: &str, case: Case) -> Cow<'_, str> {
        match self {
            Self::PreserveCase => Cow::Borrowed(name),
            Self::Language => case.apply(name),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Candidate<K> {
    pub key: K,
    pub spelling: String,
    pub authored: bool,
}

/// Give every candidate in one scope a distinct spelling, none of them in
/// `reserved`. A spelling already taken gets trailing underscores until it is
/// free. Authored spellings that are not reserved are placed first, then the
/// authored spellings `reserved` displaces, then projected ones, so a renamed
/// name never takes a spelling the user wrote. Otherwise the input order
/// decides, so callers pass candidates in a deterministic order.
pub fn allocate_distinct<'r, K: Eq + std::hash::Hash>(
    candidates: Vec<Candidate<K>>,
    reserved: impl IntoIterator<Item = &'r str>,
) -> HashMap<K, String> {
    let mut used: HashSet<String> = reserved.into_iter().map(str::to_string).collect();
    let (authored, projected): (Vec<_>, Vec<_>) = candidates
        .into_iter()
        .partition(|candidate| candidate.authored);
    let (kept, displaced): (Vec<_>, Vec<_>) = authored
        .into_iter()
        .partition(|candidate| !used.contains(&candidate.spelling));
    kept.into_iter()
        .chain(displaced)
        .chain(projected)
        .map(|candidate| {
            let spelling = allocate_one(&candidate.spelling, &mut used);
            (candidate.key, spelling)
        })
        .collect()
}

pub fn allocate_one(candidate: &str, used: &mut HashSet<String>) -> String {
    let mut spelling = candidate.to_string();
    while used.contains(&spelling) {
        spelling.push('_');
    }
    used.insert(spelling.clone());
    spelling
}

fn has_case(ch: char) -> bool {
    ch.is_lowercase() || ch.is_uppercase()
}

const KNOWN_WORDS: &[&str] = &[
    "OAuth",
    "GraphQL",
    "iOS",
    "macOS",
    "GitHub",
    "JavaScript",
    "TypeScript",
    "OpenAI",
    "YouTube",
];

fn known_word(word: &str) -> Option<&'static str> {
    KNOWN_WORDS
        .iter()
        .copied()
        .find(|known| known.eq_ignore_ascii_case(word))
}

fn known_word_at(chars: &[char], exact: bool) -> Option<usize> {
    KNOWN_WORDS
        .iter()
        .filter_map(|known| {
            let len = known.chars().count();
            let candidate = chars.get(..len)?;
            let matches = candidate.iter().zip(known.chars()).all(|(&ch, k)| {
                if exact {
                    ch == k
                } else {
                    ch.eq_ignore_ascii_case(&k)
                }
            });
            let all_caps = !candidate.iter().any(|ch| ch.is_lowercase());
            let ends_word = match chars.get(len) {
                None => true,
                Some(next) if next.is_lowercase() => false,
                Some(next) if all_caps && next.is_uppercase() => {
                    chars.get(len + 1).is_some_and(|after| after.is_lowercase())
                }
                Some(_) => true,
            };
            (matches && ends_word).then_some(len)
        })
        .max()
}

fn words(name: &str) -> Vec<&str> {
    let mut words = Vec::new();
    for run in name
        .split(|ch: char| !ch.is_alphanumeric())
        .filter(|run| !run.is_empty())
    {
        let offsets: Vec<usize> = run.char_indices().map(|(offset, _)| offset).collect();
        let chars: Vec<char> = run.chars().collect();
        let mut start = 0;
        let mut known_end = known_word_at(&chars, false).unwrap_or(0);
        for index in 1..chars.len() {
            if index < known_end {
                continue;
            }
            let [previous, ch] = [chars[index - 1], chars[index]];
            let next = chars.get(index + 1).copied();
            let mut boundary = ch.is_uppercase()
                && (previous.is_lowercase()
                    || previous.is_numeric()
                    || previous.is_uppercase() && next.is_some_and(char::is_lowercase)
                    || index == known_end);
            let known = if boundary {
                known_word_at(&chars[index..], false)
            } else if ch.is_uppercase() && previous.is_uppercase() {
                known_word_at(&chars[index..], true)
            } else {
                None
            };
            if let Some(len) = known {
                boundary = true;
                known_end = index + len;
            }
            if boundary {
                words.push(&run[start..offsets[index]]);
                start = offsets[index];
            }
        }
        words.push(&run[start..]);
    }
    words
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn snake_case_respells_only_names_that_need_it() {
        for (raw, expected) in [
            ("next_cursor", "next_cursor"),
            ("nextCursor", "next_cursor"),
            ("NextCursor", "next_cursor"),
            ("deploymentGroups", "deployment_groups"),
            ("HTTPServer", "http_server"),
            ("getURL", "get_url"),
            ("v2Api", "v2_api"),
            ("utf8", "utf8"),
            ("_privateField", "_private_field"),
            ("__dunder", "__dunder"),
            ("a__b", "a_b"),
            ("ClassifySentiment", "classify_sentiment"),
            ("_", "_"),
        ] {
            assert_eq!(Case::Snake.apply(raw), expected, "{raw}");
        }
    }

    #[test]
    fn upper_camel_case_keeps_acronyms_it_admits() {
        for (raw, expected) in [
            ("PageResult", "PageResult"),
            ("page_result", "PageResult"),
            ("pageResult", "PageResult"),
            ("LLMClient", "LLMClient"),
            ("POSITIVE", "POSITIVE"),
            ("NOT_FOUND", "NotFound"),
            ("HTTP_request", "HttpRequest"),
            ("_Hidden", "_Hidden"),
            ("foo_2", "Foo2"),
        ] {
            assert_eq!(Case::UpperCamel.apply(raw), expected, "{raw}");
        }
    }

    #[test]
    fn known_words_stay_whole_in_snake_case() {
        for (raw, expected) in [
            ("OAuthToken", "oauth_token"),
            ("getGcpOAuthProvider", "get_gcp_oauth_provider"),
            ("refreshOAuth", "refresh_oauth"),
            ("GraphQLSchema", "graphql_schema"),
            ("runGraphQLQuery", "run_graphql_query"),
            ("viaGraphQL", "via_graphql"),
            ("iOSVersion", "ios_version"),
            ("build_iOS_app", "build_ios_app"),
            ("targetIOS", "target_ios"),
            ("macOSVersion", "macos_version"),
            ("getMacOSVersion", "get_macos_version"),
            ("onMacOS", "on_macos"),
            ("GitHubRepo", "github_repo"),
            ("getGitHubRepos", "get_github_repos"),
            ("fromGitHub", "from_github"),
            ("JavaScriptFile", "javascript_file"),
            ("toJavaScriptValue", "to_javascript_value"),
            ("asJavaScript", "as_javascript"),
            ("TypeScriptConfig", "typescript_config"),
            ("emitTypeScriptTypes", "emit_typescript_types"),
            ("toTypeScript", "to_typescript"),
            ("OpenAIClient", "openai_client"),
            ("newOpenAIClient", "new_openai_client"),
            ("useOpenAI", "use_openai"),
            ("YouTubeVideo", "youtube_video"),
            ("listYouTubeVideos", "list_youtube_videos"),
            ("fromYouTube", "from_youtube"),
            ("OAuthHTTPClient", "oauth_http_client"),
            ("HTTPOAuthClient", "http_oauth_client"),
            ("GCPOAuthProvider", "gcp_oauth_provider"),
            ("getOpenAIAPIKey", "get_openai_api_key"),
            ("GraphQLAPI", "graphql_api"),
            ("iOSSDKVersion", "ios_sdk_version"),
            ("OAUTHToken", "oauth_token"),
            ("GithubClient", "github_client"),
            ("Oauth_token", "oauth_token"),
            ("OAuth2Token", "oauth2_token"),
            ("IOStream", "io_stream"),
            ("BIOSVersion", "bios_version"),
            ("KioskMode", "kiosk_mode"),
            ("OAuthorize", "o_authorize"),
            ("IOSTAT", "iostat"),
            ("OPENAIR", "openair"),
            ("readIOSTATValue", "read_iostat_value"),
            ("GITHUBAPI", "githubapi"),
            ("myoauthToken", "myoauth_token"),
            ("GitHubber", "git_hubber"),
        ] {
            assert_eq!(Case::Snake.apply(raw), expected, "{raw}");
        }
    }

    #[test]
    fn known_words_keep_their_spelling_in_upper_camel_case() {
        for (raw, expected) in [
            ("oauth_token", "OAuthToken"),
            ("gcp_oauth_provider", "GcpOAuthProvider"),
            ("graphql_schema", "GraphQLSchema"),
            ("ios_version", "IOSVersion"),
            ("macos_version", "MacOSVersion"),
            ("github_repo", "GitHubRepo"),
            ("javascript_file", "JavaScriptFile"),
            ("typescript_config", "TypeScriptConfig"),
            ("openai_client", "OpenAIClient"),
            ("youtube_video", "YouTubeVideo"),
            ("OAUTH_TOKEN", "OAuthToken"),
            ("oAuthToken", "OAuthToken"),
            ("OauthToken", "OauthToken"),
            ("GithubRepo", "GithubRepo"),
            ("OAuthToken", "OAuthToken"),
        ] {
            assert_eq!(Case::UpperCamel.apply(raw), expected, "{raw}");
        }
    }

    #[test]
    fn known_words_do_not_change_admitted_snake_case() {
        for raw in ["oauth_token", "o_auth_token", "github", "git_hub"] {
            assert_eq!(Case::Snake.apply(raw), raw, "{raw}");
        }
    }

    #[test]
    fn preserve_case_never_respells() {
        assert_eq!(
            NamingConvention::PreserveCase.spell("nextCursor", Case::Snake),
            "nextCursor"
        );
        assert_eq!(
            NamingConvention::Language.spell("nextCursor", Case::Snake),
            "next_cursor"
        );
    }

    #[test]
    fn authored_spelling_wins_a_projected_collision() {
        let allocated = allocate_distinct(
            vec![
                Candidate {
                    key: "nextCursor",
                    spelling: "next_cursor".to_string(),
                    authored: false,
                },
                Candidate {
                    key: "next_cursor",
                    spelling: "next_cursor".to_string(),
                    authored: true,
                },
                Candidate {
                    key: "baml",
                    spelling: "baml".to_string(),
                    authored: true,
                },
            ],
            ["baml"],
        );
        assert_eq!(allocated["next_cursor"], "next_cursor");
        assert_eq!(allocated["nextCursor"], "next_cursor_");
        assert_eq!(allocated["baml"], "baml_");
    }

    #[test]
    fn a_renamed_spelling_never_takes_an_authored_one() {
        let candidate = |key, spelling: &str, authored| Candidate {
            key,
            spelling: spelling.to_string(),
            authored,
        };
        let allocated = allocate_distinct(
            vec![
                candidate("value", "Value", false),
                candidate("Value", "Value", true),
                candidate("Value_", "Value_", true),
            ],
            ["Value"],
        );
        assert_eq!(allocated["Value_"], "Value_");
        assert_eq!(allocated["Value"], "Value__");
        assert_eq!(allocated["value"], "Value___");
    }
}
