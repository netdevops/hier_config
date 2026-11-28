use crate::models::{
    FullTextSubRule, IdempotentCommandsAvoidRule, IdempotentCommandsRule, IndentAdjustRule,
    MatchRule, NegationDefaultWhenRule, NegationDefaultWithRule, NegationRule, NegationStrategy,
    NegationSubRule, OrderingRule, ParentAllowsDuplicateChildRule, PerLineSubRule, Platform,
    SectionalExitingRule, SectionalOverwriteNoNegateRule, SectionalOverwriteRule, StringPattern,
    UnusedObjectRule,
};
use crate::regex_cache::{MatchRegex, python_replacement, rule_regex};
use serde::{Deserialize, Serialize};
use std::sync::{Arc, OnceLock, RwLock};

/// Collection of all rule sets for a platform driver.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DriverRules {
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub full_text_sub: Vec<FullTextSubRule>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub idempotent_commands: Vec<IdempotentCommandsRule>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub idempotent_commands_avoid: Vec<IdempotentCommandsAvoidRule>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub indent_adjust: Vec<IndentAdjustRule>,
    #[serde(
        default = "default_indentation",
        skip_serializing_if = "is_default_indentation"
    )]
    pub indentation: usize,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub negation_default_when: Vec<NegationDefaultWhenRule>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub negate_with: Vec<NegationDefaultWithRule>,
    /// Unified, order-sensitive negation rules.
    ///
    /// When non-empty this list drives negation and the three v3 lists are
    /// folded in after it, mirroring `HConfigDriverRules.all_negation_rules()`
    /// on the Python side.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub negation: Vec<NegationRule>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub ordering: Vec<OrderingRule>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub parent_allows_duplicate_child: Vec<ParentAllowsDuplicateChildRule>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub per_line_sub: Vec<PerLineSubRule>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub sectional_exiting: Vec<SectionalExitingRule>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub sectional_overwrite: Vec<SectionalOverwriteRule>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub sectional_overwrite_no_negate: Vec<SectionalOverwriteNoNegateRule>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub negation_sub: Vec<NegationSubRule>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub unused_objects: Vec<UnusedObjectRule>,
    /// Names of the post-load callbacks that are still enabled.
    ///
    /// `None` means "every callback the platform defines", which is what a
    /// pure-Rust caller wants. The Python bindings set it from the driver's
    /// `post_load_callbacks` so removing a callback there also disables its
    /// core-owned implementation (#286).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub enabled_post_load: Option<Vec<String>>,
}

const fn default_indentation() -> usize {
    2
}

macro_rules! serde_skip_default_copy {
    ($fn_name:ident, $type:ty, $default:expr) => {
        const fn $fn_name(val: &$type) -> bool {
            *val == $default
        }
    };
}
serde_skip_default_copy!(is_default_indentation, usize, default_indentation());

/// Reports whether `s` contains a Python-style regex backreference.
///
/// Used to keep `negate_with` templating opt-in: a `use` string without
/// backreferences is emitted verbatim and never touches the regex engine.
fn has_backreference(s: &str) -> bool {
    let mut chars = s.chars();
    while let Some(c) = chars.next() {
        if c == '\\'
            && let Some('1'..='9' | 'g') = chars.next()
        {
            return true;
        }
    }
    false
}

impl Default for DriverRules {
    fn default() -> Self {
        Self {
            full_text_sub: Vec::new(),
            idempotent_commands: Vec::new(),
            idempotent_commands_avoid: Vec::new(),
            indent_adjust: Vec::new(),
            indentation: default_indentation(),
            negation_default_when: Vec::new(),
            negate_with: Vec::new(),
            negation: Vec::new(),
            ordering: Vec::new(),
            enabled_post_load: None,
            parent_allows_duplicate_child: Vec::new(),
            per_line_sub: Vec::new(),
            sectional_exiting: Vec::new(),
            sectional_overwrite: Vec::new(),
            sectional_overwrite_no_negate: Vec::new(),
            negation_sub: Vec::new(),
            unused_objects: Vec::new(),
        }
    }
}

impl DriverRules {
    /// Validates rule regexes before parsing or evaluating a configuration.
    ///
    /// # Errors
    ///
    /// Invalid patterns or replacement templates, and unsupported syntax in
    /// capture-producing rules, are rejected with the relevant field name.
    pub fn validate_regexes(&self) -> Result<(), String> {
        let substitution = |field: &str, search: &str, replace: &str| {
            let re = rule_regex(search).map_err(|e| format!("{field}: {e}"))?;
            python_replacement(&re, replace)
                .map(|_| ())
                .map_err(|e| format!("{field} replacement: {e}"))
        };
        for rule in &self.per_line_sub {
            substitution("per_line_sub", &rule.search, &rule.replace)?;
        }
        for rule in &self.full_text_sub {
            substitution("full_text_sub", &rule.search, &rule.replace)?;
        }
        for rule in &self.negation_sub {
            substitution("negation_sub", &rule.search, &rule.replace)?;
        }
        for rule in &self.negation {
            if rule.strategy == NegationStrategy::RegexSub {
                substitution("negation REGEX_SUB", &rule.search, &rule.replace)?;
            } else if rule.strategy == NegationStrategy::Replace {
                validate_negate_with(&rule.as_default_with())?;
            }
        }
        for rule in &self.negate_with {
            validate_negate_with(rule)?;
        }
        for rule in &self.idempotent_commands {
            for matching in &rule.match_rules {
                if let Some(pattern) = &matching.re_search {
                    rule_regex(pattern).map_err(|e| format!("idempotent_commands: {e}"))?;
                }
            }
        }
        for rule in &self.indent_adjust {
            MatchRegex::cached(&rule.start_expression)
                .map_err(|e| format!("indent_adjust.start_expression: {e}"))?;
            MatchRegex::cached(&rule.end_expression)
                .map_err(|e| format!("indent_adjust.end_expression: {e}"))?;
        }
        for rule in &self.unused_objects {
            rule_regex(&rule.name_re).map_err(|e| format!("unused_objects.name_re: {e}"))?;
        }
        Ok(())
    }

    /// Returns negation rules in evaluation order.
    ///
    /// Mirrors `HConfigDriverRules.all_negation_rules()`: when no v3-spelled
    /// rules are present the unified list is used verbatim, otherwise the v3
    /// lists are folded in after it. Returns `None` on the fast path where
    /// there is no unified list at all, letting callers avoid the allocation
    /// and walk the v3 vectors directly.
    pub(crate) fn resolved_negation(&self) -> Option<Vec<NegationRule>> {
        if self.negation.is_empty() {
            return None;
        }
        let mut resolved = self.negation.clone();
        resolved.extend(self.negation_default_when.iter().map(|rule| NegationRule {
            strategy: NegationStrategy::Default,
            match_rules: rule.match_rules.clone(),
            use_cmd: String::new(),
            search: String::new(),
            replace: String::new(),
        }));
        resolved.extend(self.negate_with.iter().map(|rule| NegationRule {
            strategy: NegationStrategy::Replace,
            match_rules: rule.match_rules.clone(),
            use_cmd: rule.use_cmd.clone(),
            search: String::new(),
            replace: String::new(),
        }));
        resolved.extend(self.negation_sub.iter().map(|rule| NegationRule {
            strategy: NegationStrategy::RegexSub,
            match_rules: rule.match_rules.clone(),
            use_cmd: String::new(),
            search: rule.search.clone(),
            replace: rule.replace.clone(),
        }));
        Some(resolved)
    }

    /// Reports whether any negation rules exist that use `Replace` strategy (negate-with).
    #[inline]
    #[must_use]
    pub(crate) fn has_negate_with(&self) -> bool {
        !self.negate_with.is_empty()
            || self
                .negation
                .iter()
                .any(|r| r.strategy == NegationStrategy::Replace)
    }
}

fn validate_negate_with(rule: &NegationDefaultWithRule) -> Result<(), String> {
    if has_backreference(&rule.use_cmd)
        && let Some(pattern) = rule
            .match_rules
            .iter()
            .rev()
            .find_map(|rule| rule.re_search.as_deref())
    {
        let re = rule_regex(pattern).map_err(|e| format!("negate_with: {e}"))?;
        python_replacement(&re, &rule.use_cmd)
            .map_err(|e| format!("negate_with replacement: {e}"))?;
    }
    Ok(())
}

/// Platform driver holding rules and syntax specifics (e.g. indentation, negation prefixes).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Driver {
    pub platform: Platform,
    pub rules: DriverRules,
    pub negation_prefix: String,
    pub declaration_prefix: String,
}

impl Default for Driver {
    fn default() -> Self {
        Self::for_platform(Platform::Generic)
    }
}

impl Driver {
    /// Returns the embedded raw JSON string defining the platform rules for `platform`.
    #[must_use]
    pub fn rules_json_for_platform(platform: Platform) -> &'static str {
        crate::platforms::rules_json_for_platform(platform)
    }

    /// Creates a driver for the specified platform with its default rules.
    ///
    /// # Panics
    ///
    /// Panics if the platform rules JSON compiled into the binary is malformed. This
    /// is a build-time invariant: the files are validated by the test suite, so a
    /// panic here indicates a corrupted build artifact rather than bad input.
    ///
    /// # Example
    ///
    /// ```
    /// use hier_config_core::{Driver, Platform};
    ///
    /// let driver = Driver::for_platform(Platform::CiscoIos);
    /// assert_eq!(driver.platform, Platform::CiscoIos);
    /// assert_eq!(driver.negation_prefix, "no ");
    /// assert!(!driver.rules.idempotent_commands.is_empty());
    /// ```
    pub fn for_platform(platform: Platform) -> Self {
        // Cloning the shared copy is several times cheaper than deserialising the
        // embedded rules JSON, which every new tree would otherwise repeat.
        (*Self::cached_for_platform(platform)).clone()
    }

    /// Deserialises the platform's embedded rules; [`Self::cached_for_platform`]
    /// does this once per platform.
    pub(crate) fn deserialize_for_platform(platform: Platform) -> Self {
        #[derive(Deserialize)]
        struct PlatformData {
            #[serde(default)]
            platform: Option<Platform>,
            rules: DriverRules,
            negation_prefix: String,
            #[serde(default)]
            declaration_prefix: Option<String>,
        }

        let rules_json = Self::rules_json_for_platform(platform);

        let parsed: PlatformData =
            serde_json::from_str(rules_json).expect("Valid embedded platform rules JSON");

        if let Some(embedded_platform) = parsed.platform {
            debug_assert_eq!(
                embedded_platform, platform,
                "Embedded rules JSON platform tag does not match requested platform"
            );
        }

        let declaration_prefix = parsed.declaration_prefix.unwrap_or_default();

        Self {
            platform,
            rules: parsed.rules,
            negation_prefix: parsed.negation_prefix,
            declaration_prefix,
        }
    }

    /// Returns a cached, shared [`Driver`] for `platform`.
    ///
    /// The embedded rules JSON is deserialized once per platform for the life of
    /// the process. Call sites that only read a driver's syntax (e.g.
    /// negation/declaration prefixes), such as the per-call
    /// `driver_swap_negation` Python binding, should use this rather than
    /// [`Self::for_platform`], which clones it.
    ///
    /// # Panics
    ///
    /// Panics if the internal cache lock is poisoned, which only happens if another
    /// thread already panicked while holding it.
    pub fn cached_for_platform(platform: Platform) -> Arc<Self> {
        static CACHE: OnceLock<RwLock<std::collections::HashMap<Platform, Arc<Driver>>>> =
            OnceLock::new();
        let cache = CACHE.get_or_init(|| RwLock::new(std::collections::HashMap::new()));

        if let Some(driver) = cache.read().unwrap().get(&platform) {
            return Arc::clone(driver);
        }

        let driver = Arc::new(Self::deserialize_for_platform(platform));
        Arc::clone(
            cache
                .write()
                .unwrap()
                .entry(platform)
                .or_insert_with(|| driver),
        )
    }

    /// Strips the negation prefix from `text`.
    pub fn text_without_negation<'a>(&self, text: &'a str) -> &'a str {
        text.strip_prefix(&self.negation_prefix).unwrap_or(text)
    }

    /// Toggles the negation prefix on `text`, returning an error if the syntax is invalid for the platform.
    ///
    /// # Errors
    ///
    /// Returns an error message if the command does not start with an expected prefix (e.g. on `JunOS`).
    pub fn try_swap_negation(&self, text: &str) -> Result<String, String> {
        crate::platforms::try_swap_negation(
            self.platform,
            &self.negation_prefix,
            &self.declaration_prefix,
            text,
        )
    }

    /// Toggles the negation prefix on `text`.
    pub fn swap_negation(&self, text: &str) -> String {
        self.try_swap_negation(text)
            .unwrap_or_else(|_| text.to_string())
    }

    /// Computes the negation string for `text` given its lineage.
    ///
    /// # Panics
    ///
    /// Panics for invalid rule regexes. Use [`Self::try_compute_negation`] for
    /// dynamically supplied rules.
    pub fn compute_negation(
        &self,
        text: &str,
        is_lineage_match: impl Fn(&[MatchRule]) -> bool,
    ) -> String {
        self.try_compute_negation(text, is_lineage_match)
            .expect("invalid negation rule")
    }

    /// Computes a negation while reporting invalid regex rules.
    ///
    /// # Errors
    ///
    /// Returns an error for unsupported patterns or malformed replacement templates.
    pub fn try_compute_negation(
        &self,
        text: &str,
        is_lineage_match: impl Fn(&[MatchRule]) -> bool,
    ) -> Result<String, String> {
        if let Some(resolved) = self.rules.resolved_negation() {
            return self.compute_negation_unified(text, &resolved, is_lineage_match);
        }

        // 1. negate_with rule
        for rule in &self.rules.negate_with {
            if is_lineage_match(&rule.match_rules) {
                return Self::try_expand_negate_with(text, rule);
            }
        }

        // 2. negation_default_when rule
        for rule in &self.rules.negation_default_when {
            if is_lineage_match(&rule.match_rules) {
                let stripped = self.text_without_negation(text);
                return Ok(format!("default {stripped}"));
            }
        }

        // 3. negation_sub rule
        for rule in &self.rules.negation_sub {
            if is_lineage_match(&rule.match_rules) {
                let negated = format!("{}{}", self.negation_prefix, text);
                let re = rule_regex(&rule.search)?;
                let rust_replace = python_replacement(&re, &rule.replace)?;
                return Ok(re.replace_all(&negated, rust_replace.as_str()).to_string());
            }
        }

        // 4. swap negation
        self.try_swap_negation(text)
    }

    /// Resolves negation against the unified rule list.
    ///
    /// `Replace` wins over everything, matching the Python contract where
    /// `negate_with()` is consulted before the remaining strategies; the rest
    /// are then evaluated in declaration order rather than grouped by kind.
    fn compute_negation_unified(
        &self,
        text: &str,
        resolved: &[NegationRule],
        is_lineage_match: impl Fn(&[MatchRule]) -> bool,
    ) -> Result<String, String> {
        for rule in resolved {
            if rule.strategy == NegationStrategy::Replace && is_lineage_match(&rule.match_rules) {
                return Self::try_expand_negate_with(text, &rule.as_default_with());
            }
        }

        for rule in resolved {
            match rule.strategy {
                NegationStrategy::Default if is_lineage_match(&rule.match_rules) => {
                    let stripped = self.text_without_negation(text);
                    return Ok(format!("default {stripped}"));
                }
                NegationStrategy::RegexSub if is_lineage_match(&rule.match_rules) => {
                    let negated = format!("{}{}", self.negation_prefix, text);
                    let re = rule_regex(&rule.search)?;
                    let rust_replace = python_replacement(&re, &rule.replace)?;
                    return Ok(re.replace_all(&negated, rust_replace.as_str()).to_string());
                }
                _ => {}
            }
        }

        self.try_swap_negation(text)
    }

    /// Resolves a [`NegationDefaultWithRule`]'s replacement command.
    ///
    /// When `use` contains Python-style backreferences (`\1`, `\g<name>`) they are
    /// interpolated from the capture groups of the last `match_rules` entry that
    /// carries an `re_search` pattern — that entry is the one matching the node
    /// itself rather than an ancestor. Templates let a single rule express the
    /// "keep the first N words, then substitute the tail" shape that previously
    /// required an imperative `negate_with()` override.
    ///
    /// Falls back to the literal `use` string when there are no backreferences,
    /// when no `re_search` is present, or when the pattern does not match.
    pub(crate) fn try_expand_negate_with(
        text: &str,
        rule: &NegationDefaultWithRule,
    ) -> Result<String, String> {
        if !has_backreference(&rule.use_cmd) {
            return Ok(rule.use_cmd.clone());
        }
        let Some(pattern) = rule
            .match_rules
            .iter()
            .rev()
            .find_map(|match_rule| match_rule.re_search.as_deref())
        else {
            return Ok(rule.use_cmd.clone());
        };
        let re = rule_regex(pattern)?;
        let replacement = python_replacement(&re, &rule.use_cmd)?;
        let Some(captures) = re.captures(text) else {
            return Ok(rule.use_cmd.clone());
        };
        // `expand` builds the command from the template alone, so an unanchored
        // pattern cannot leak unmatched leading/trailing text into the result.
        let mut expanded = String::new();
        captures.expand(&replacement, &mut expanded);
        Ok(expanded)
    }

    /// Determines the exit command for a section.
    pub fn sectional_exit(
        &self,
        has_children: bool,
        is_lineage_match: impl Fn(&[MatchRule]) -> bool,
    ) -> Option<String> {
        self.sectional_exit_line(has_children, is_lineage_match)
            .map(|(text, _)| text.to_string())
    }

    /// Every text [`Self::sectional_exit_line`] can return, in rule order, possibly
    /// with repeats.
    pub fn possible_sectional_exit_texts(&self) -> impl Iterator<Item = &str> {
        let default = crate::platforms::default_sectional_exit(self.platform);
        self.rules
            .sectional_exiting
            .iter()
            .filter(|rule| !rule.exit_text.is_empty())
            .map(move |rule| {
                if rule.exit_text == "exit" {
                    default
                } else {
                    rule.exit_text.as_str()
                }
            })
            .chain(std::iter::once(default))
    }

    /// Like [`Self::sectional_exit`], borrowing the exit text and also returning
    /// whether it renders at the parent's indentation level.
    ///
    /// Both come from the first matching `sectional_exiting` rule, so renderers
    /// evaluate the lineage rules once per node instead of twice.
    pub fn sectional_exit_line(
        &self,
        has_children: bool,
        is_lineage_match: impl Fn(&[MatchRule]) -> bool,
    ) -> Option<(&str, bool)> {
        self.sectional_exit_line_where(has_children, |_, rules| is_lineage_match(rules))
    }

    /// Like [`Self::sectional_exit_line`], also passing each rule's index in
    /// `sectional_exiting` so callers can consult a precomputed candidate set.
    pub fn sectional_exit_line_where(
        &self,
        has_children: bool,
        is_lineage_match: impl Fn(usize, &[MatchRule]) -> bool,
    ) -> Option<(&str, bool)> {
        for (index, exit_rule) in self.rules.sectional_exiting.iter().enumerate() {
            if is_lineage_match(index, &exit_rule.match_rules) {
                if exit_rule.exit_text.is_empty() {
                    return None;
                }
                // Python applies the Huawei VRP `exit` -> `quit` mapping in
                // `HuaweiVrpDriver.sectional_exit` *after* the rule lookup has
                // returned, so a rule that explicitly declares the generic
                // default still renders as the platform token. Route the literal
                // through the platform default to keep that parity; this is a
                // no-op for every platform except Huawei VRP. Compare against
                // `"exit"` exactly, matching Python's plain `==`.
                let text = if exit_rule.exit_text == "exit" {
                    crate::platforms::default_sectional_exit(self.platform)
                } else {
                    exit_rule.exit_text.as_str()
                };
                return Some((text, exit_rule.exit_text_parent_level));
            }
        }
        has_children.then(|| {
            (
                crate::platforms::default_sectional_exit(self.platform),
                false,
            )
        })
    }

    /// Computes the idempotency key for a node's lineage.
    ///
    /// # Panics
    ///
    /// Panics for invalid rule regexes. Use [`Self::try_idempotency_key`] for
    /// dynamically supplied rules.
    pub fn idempotency_key(
        &self,
        lineage_texts: &[&str],
        match_rules: &[MatchRule],
    ) -> Vec<String> {
        self.try_idempotency_key(lineage_texts, match_rules)
            .expect("invalid idempotency rule")
    }

    /// Computes idempotency keys without silently ignoring unsupported regexes.
    ///
    /// # Errors
    ///
    /// Returns an error for invalid or unsupported capture-producing patterns.
    pub fn try_idempotency_key(
        &self,
        lineage_texts: &[&str],
        match_rules: &[MatchRule],
    ) -> Result<Vec<String>, String> {
        let mut key = Vec::new();
        self.try_idempotency_key_into(lineage_texts, match_rules, &mut key)?;
        Ok(key)
    }

    /// [`Self::try_idempotency_key`] written into `key`, reusing the strings it
    /// already holds.
    ///
    /// Remediation compares a node's key against every candidate sibling's, so
    /// rebuilding each component from fresh `String`s dominated the comparison.
    ///
    /// # Errors
    ///
    /// Returns an error for invalid or unsupported capture-producing patterns.
    pub fn try_idempotency_key_into(
        &self,
        lineage_texts: &[&str],
        match_rules: &[MatchRule],
        key: &mut Vec<String>,
    ) -> Result<(), String> {
        if lineage_texts.len() != match_rules.len() {
            key.clear();
            return Ok(());
        }
        key.resize_with(lineage_texts.len(), String::new);
        for ((text, rule), component) in lineage_texts.iter().zip(match_rules).zip(key.iter_mut()) {
            component.clear();
            self.write_idempotency_component(text, rule, component)?;
        }
        Ok(())
    }

    /// Writes one lineage level's key: its parts joined by `;`.
    fn write_idempotency_component(
        &self,
        text: &str,
        rule: &MatchRule,
        out: &mut String,
    ) -> Result<(), String> {
        fn part(out: &mut String, kind: &str, value: &str) {
            if !out.is_empty() {
                out.push(';');
            }
            out.push_str(kind);
            out.push('|');
            out.push_str(value);
        }
        let normalized_text = self.text_without_negation(text);

        if let Some(equals) = &rule.equals {
            match equals {
                StringPattern::Single(s) => part(out, "equals", s),
                StringPattern::Multiple(_) => part(out, "equals", text),
            }
        }
        if let Some(startswith) = &rule.startswith
            && let Some(matched) = match_prefix(normalized_text, startswith)
        {
            part(out, "startswith", matched);
        }
        if let Some(endswith) = &rule.endswith
            && let Some(matched) = match_suffix(normalized_text, endswith)
        {
            part(out, "endswith", matched);
        }
        if let Some(contains) = &rule.contains
            && let Some(matched) = match_contains(normalized_text, contains)
        {
            part(out, "contains", matched);
        }
        if let Some(pattern) = &rule.re_search
            && let Some(key) = Self::key_from_regex(pattern, normalized_text, text)?
        {
            part(out, "re", &key);
        }
        // Every part is non-empty (`kind|value`), so an empty buffer means none matched.
        if out.is_empty() {
            part(out, "text", normalized_text);
        }
        Ok(())
    }

    fn key_from_regex(
        pattern: &str,
        normalized_text: &str,
        original_text: &str,
    ) -> Result<Option<String>, String> {
        let re = rule_regex(pattern)?;
        let (matched, source) = if let Some(m) = re.find(normalized_text) {
            (m, normalized_text)
        } else {
            let Some(m) = re.find(original_text) else {
                return Ok(None);
            };
            (m, original_text)
        };

        if re.captures_len() > 1
            && let Some(caps) = re.captures(source)
        {
            let groups: Vec<&str> = caps
                .iter()
                .skip(1)
                .map(|m| m.map_or("", |m| m.as_str().trim()))
                .collect();
            if groups.iter().any(|group| !group.is_empty()) {
                return Ok(Some(groups.join("|")));
            }
        }

        let trimmed_pattern = pattern.trim_end_matches('$');
        for suffix in &[".*", ".+"] {
            if let Some(candidate_pattern) = trimmed_pattern.strip_suffix(suffix) {
                if candidate_pattern.is_empty() {
                    break;
                }
                if let Some(candidate_re) = crate::regex_cache::regex(candidate_pattern)
                    && let Some(m) = candidate_re.find(source)
                {
                    let candidate = m.as_str().trim();
                    if !candidate.is_empty() {
                        return Ok(Some(candidate.to_string()));
                    }
                }
                break;
            }
        }

        Ok(Some(matched.as_str().trim().to_string()))
    }
}

fn match_prefix<'a>(value: &'a str, pattern: &'a StringPattern) -> Option<&'a str> {
    match pattern {
        StringPattern::Single(s) => {
            if value.starts_with(s) {
                Some(s.as_str())
            } else {
                None
            }
        }
        StringPattern::Multiple(v) => v
            .iter()
            .filter(|s| value.starts_with(s.as_str()))
            .max_by_key(|s| s.len())
            .map(String::as_str),
    }
}

fn match_suffix<'a>(value: &'a str, pattern: &'a StringPattern) -> Option<&'a str> {
    match pattern {
        StringPattern::Single(s) => {
            if value.ends_with(s) {
                Some(s.as_str())
            } else {
                None
            }
        }
        StringPattern::Multiple(v) => v
            .iter()
            .filter(|s| value.ends_with(s.as_str()))
            .max_by_key(|s| s.len())
            .map(String::as_str),
    }
}

fn match_contains<'a>(value: &'a str, pattern: &'a StringPattern) -> Option<&'a str> {
    match pattern {
        StringPattern::Single(s) => {
            if value.contains(s) {
                Some(s.as_str())
            } else {
                None
            }
        }
        StringPattern::Multiple(v) => v
            .iter()
            .filter(|s| value.contains(s.as_str()))
            .max_by_key(|s| s.len())
            .map(String::as_str),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn unified(strategy: NegationStrategy, equals: &str) -> NegationRule {
        NegationRule {
            strategy,
            match_rules: vec![MatchRule::equals(equals)],
            use_cmd: String::new(),
            search: String::new(),
            replace: String::new(),
        }
    }

    #[test]
    fn test_unified_negation_rules_are_evaluated_in_declaration_order() {
        let mut driver = Driver::for_platform(Platform::Generic);
        let mut regex_sub = unified(NegationStrategy::RegexSub, "ip access-list foo");
        regex_sub.search = r"^no ip access-list (\S+)$".to_string();
        regex_sub.replace = r"no ip access-list extended \1".to_string();
        // REGEX_SUB is declared first, so it must win over the later DEFAULT
        // rule even though the legacy engine grouped DEFAULT ahead of it.
        driver.rules.negation = vec![
            regex_sub,
            unified(NegationStrategy::Default, "ip access-list foo"),
        ];

        let negated = driver.compute_negation("ip access-list foo", |rules| {
            rules.iter().all(|r| r.equals.is_some())
        });

        assert_eq!(negated, "no ip access-list extended foo");
    }

    #[test]
    fn test_replace_strategy_is_consulted_before_earlier_rules() {
        let mut driver = Driver::for_platform(Platform::Generic);
        let mut replace = unified(NegationStrategy::Replace, "shutdown");
        replace.use_cmd = "no shutdown".to_string();
        // REPLACE is declared last but must still win, mirroring the Python
        // contract where `negate_with()` runs before the other strategies.
        driver.rules.negation = vec![unified(NegationStrategy::Default, "shutdown"), replace];

        let negated =
            driver.compute_negation("shutdown", |rules| rules.iter().all(|r| r.equals.is_some()));

        assert_eq!(negated, "no shutdown");
    }

    #[test]
    fn test_v3_rules_are_folded_in_after_the_unified_list() {
        let mut driver = Driver::for_platform(Platform::Generic);
        driver.rules.negation = vec![unified(NegationStrategy::Default, "other")];
        driver.rules.negation_default_when = vec![NegationDefaultWhenRule {
            match_rules: vec![MatchRule::equals("shutdown")],
        }];

        let negated = driver.compute_negation("shutdown", |rules| {
            rules.iter().any(|r| {
                r.equals
                    .as_ref()
                    .is_some_and(|p| p.matches_equals("shutdown"))
            })
        });

        assert_eq!(negated, "default shutdown");
    }

    #[test]
    fn test_driver_negation() {
        let driver = Driver::for_platform(Platform::Generic);
        assert_eq!(driver.swap_negation("shutdown"), "no shutdown");
        assert_eq!(driver.swap_negation("no shutdown"), "shutdown");
        assert_eq!(driver.text_without_negation("no shutdown"), "shutdown");
    }

    #[test]
    fn test_negate_with_interpolates_capture_groups_from_the_last_match_rule() {
        let mut driver = Driver::for_platform(Platform::Generic);
        driver.rules.negate_with.insert(
            0,
            NegationDefaultWithRule {
                match_rules: vec![MatchRule::re_search(
                    r"^(aaa port-access authenticator \S+ tx-period) \d+$",
                )],
                use_cmd: r"\1 30".to_string(),
            },
        );
        assert_eq!(
            driver.compute_negation("aaa port-access authenticator 1/1 tx-period 3", |_| true),
            "aaa port-access authenticator 1/1 tx-period 30"
        );
    }

    #[test]
    fn test_negate_with_without_backreferences_stays_literal() {
        let mut driver = Driver::for_platform(Platform::Generic);
        driver.rules.negate_with.insert(
            0,
            NegationDefaultWithRule {
                match_rules: vec![MatchRule::equals("disable")],
                use_cmd: "enable".to_string(),
            },
        );
        assert_eq!(driver.compute_negation("disable", |_| true), "enable");
    }

    #[test]
    fn test_negate_with_backreference_falls_back_to_literal_when_regex_does_not_match() {
        let mut driver = Driver::for_platform(Platform::Generic);
        driver.rules.negate_with.insert(
            0,
            NegationDefaultWithRule {
                match_rules: vec![MatchRule::re_search(r"^(never matches this)$")],
                use_cmd: r"\1 30".to_string(),
            },
        );
        assert_eq!(
            driver.compute_negation("some other line", |_| true),
            r"\1 30"
        );
    }

    #[test]
    fn test_driver_idempotency_key() {
        let driver = Driver::for_platform(Platform::CiscoIos);
        let rules = vec![MatchRule::startswith("description ")];
        let key1 = driver.idempotency_key(&["description Primary link"], &rules);
        let key2 = driver.idempotency_key(&["description Backup link"], &rules);
        assert_eq!(key1, key2);
        assert_eq!(key1, vec!["startswith|description ".to_string()]);
    }

    #[test]
    fn test_all_13_platforms_embedded_rules_load_and_match() {
        for platform in Platform::ALL {
            let driver = Driver::for_platform(platform);
            assert_eq!(driver.platform, platform);
        }
    }

    #[test]
    fn test_embedded_platform_json_field_matches_requested_platform() {
        // `for_platform` only cross-checks the embedded `"platform"` field against the
        // caller-supplied platform via `debug_assert_eq!`, which release builds compile
        // out. This test independently parses the raw JSON so a stale/copy-pasted
        // `"platform"` value is caught by the test suite regardless of build profile.
        for platform in Platform::ALL {
            let raw = Driver::rules_json_for_platform(platform);
            let value: serde_json::Value =
                serde_json::from_str(raw).expect("valid embedded platform rules JSON");
            let embedded_platform: Platform = serde_json::from_value(value["platform"].clone())
                .expect("embedded rules JSON must have a valid \"platform\" field");
            assert_eq!(
                embedded_platform, platform,
                "embedded \"platform\" field in {platform:?}'s rules JSON does not match"
            );
        }
    }

    #[test]
    fn test_declaration_prefix_platforms() {
        assert_eq!(
            Driver::for_platform(Platform::JuniperJunos).declaration_prefix,
            "set "
        );
        assert_eq!(
            Driver::for_platform(Platform::Vyos).declaration_prefix,
            "set "
        );
        assert_eq!(
            Driver::for_platform(Platform::NokiaSrl).declaration_prefix,
            "set "
        );
        assert_eq!(
            Driver::for_platform(Platform::FortinetFortios).declaration_prefix,
            "set "
        );
        assert_eq!(
            Driver::for_platform(Platform::CiscoIos).declaration_prefix,
            ""
        );
        assert_eq!(
            Driver::for_platform(Platform::Generic).declaration_prefix,
            ""
        );
    }

    #[test]
    fn test_try_swap_negation_junos() {
        let driver = Driver::for_platform(Platform::JuniperJunos);
        assert_eq!(
            driver.try_swap_negation("set vlans test_vlan vlan-id 100"),
            Ok("delete vlans test_vlan vlan-id 100".to_string())
        );
        assert_eq!(
            driver.try_swap_negation("delete vlans test_vlan vlan-id 100"),
            Ok("set vlans test_vlan vlan-id 100".to_string())
        );
        assert!(
            driver
                .try_swap_negation("vlans test_vlan vlan-id 100")
                .is_err()
        );
        let err = driver
            .try_swap_negation("vlans test_vlan vlan-id 100")
            .unwrap_err();
        assert!(err.contains("did not start with"));
        assert!(err.contains("delete "));
        assert!(err.contains("set "));
    }

    #[test]
    fn test_try_swap_negation_fortinet() {
        let driver = Driver::for_platform(Platform::FortinetFortios);
        assert_eq!(
            driver.try_swap_negation("set ip 10.0.0.1 255.255.255.0"),
            Ok("unset ip".to_string())
        );
        assert_eq!(
            driver.try_swap_negation("unset ip"),
            Ok("set ip".to_string())
        );
    }

    #[test]
    fn test_try_swap_negation_vyos_and_nokia_srl_no_match_returns_unchanged() {
        for platform in [Platform::Vyos, Platform::NokiaSrl] {
            let driver = Driver::for_platform(platform);
            assert_eq!(
                driver.try_swap_negation("interfaces ethernet eth0 address 192.168.1.1/24"),
                Ok("interfaces ethernet eth0 address 192.168.1.1/24".to_string())
            );
        }
    }

    #[test]
    fn test_try_swap_negation_huawei() {
        let driver = Driver::for_platform(Platform::HuaweiVrp);
        assert_eq!(
            driver.try_swap_negation("undo description Uplink"),
            Ok("description Uplink".to_string())
        );
        assert_eq!(
            driver.try_swap_negation("description Uplink"),
            Ok("undo description".to_string())
        );
        assert_eq!(
            driver.try_swap_negation("alias test"),
            Ok("undo alias".to_string())
        );
        assert_eq!(
            driver.try_swap_negation("rule 5 remark Important rule"),
            Ok("undo rule 5 remark".to_string())
        );
    }

    #[test]
    fn test_cached_for_platform_reuses_the_same_instance_and_matches_for_platform() {
        let cached_first = Driver::cached_for_platform(Platform::CiscoIos);
        let cached_second = Driver::cached_for_platform(Platform::CiscoIos);
        assert!(Arc::ptr_eq(&cached_first, &cached_second));
        assert_eq!(*cached_first, Driver::for_platform(Platform::CiscoIos));
    }
}
