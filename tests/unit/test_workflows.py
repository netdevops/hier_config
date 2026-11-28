import pytest

from hier_config import HConfig, RemediationPlugin, WorkflowRemediation
from hier_config.exceptions import (
    DuplicateChildError,
    IncompatibleDriverError,
    InvalidConfigError,
)
from hier_config.models import Platform, TagRule


@pytest.fixture(name="wfr")
def workflow_remediation(
    running_config: str, generated_config: str
) -> WorkflowRemediation:
    return WorkflowRemediation(
        running_config=HConfig.from_text(Platform.CISCO_IOS, running_config),
        generated_config=HConfig.from_text(Platform.CISCO_IOS, generated_config),
    )


def test_config_lengths(wfr: WorkflowRemediation) -> None:
    assert wfr.running_config.children
    assert wfr.generated_config.children
    assert wfr.remediation_config.children
    assert wfr.rollback_config.children


def test_from_strings_preserves_running_error_precedence() -> None:
    with pytest.raises(DuplicateChildError, match="running"):
        WorkflowRemediation.from_strings(
            Platform.GENERIC, "running\nrunning", "generated\ngenerated"
        )
    with pytest.raises(DuplicateChildError, match="generated"):
        WorkflowRemediation.from_strings(
            Platform.GENERIC, "running", "generated\ngenerated"
        )


def test_from_strings_matches_separate_loads() -> None:
    running = "interface Ethernet1\n description old\n"
    intended = "interface Ethernet1\n description new\n"
    workflow = WorkflowRemediation.from_strings(Platform.CISCO_IOS, running, intended)
    assert (
        workflow.running_config.dump_simple()
        == HConfig.from_text(Platform.CISCO_IOS, running).dump_simple()
    )
    assert (
        workflow.generated_config.dump_simple()
        == HConfig.from_text(Platform.CISCO_IOS, intended).dump_simple()
    )


def test_from_strings_reports_the_running_config_error_first() -> None:
    running = "banner motd ^\nnever closed\n"
    generated = "banner motd #\nnever closed\n"
    with pytest.raises(InvalidConfigError, match=r'"banner motd \^"'):
        WorkflowRemediation.from_strings(Platform.CISCO_IOS, running, generated)
    with pytest.raises(InvalidConfigError, match='"banner motd #"'):
        WorkflowRemediation.from_strings(Platform.CISCO_IOS, "hostname r1\n", generated)


def test_from_strings_matches_separate_parses() -> None:
    running_text = "hostname r1\nspanning-tree mode rapid-pvst\n"
    intended_text = "hostname r1\n"
    workflow = WorkflowRemediation.from_strings(
        Platform.CISCO_IOS, running_text, intended_text
    )
    running = HConfig.from_text(Platform.CISCO_IOS, running_text)
    intended = HConfig.from_text(Platform.CISCO_IOS, intended_text)
    assert (
        workflow.remediation_config.dump_simple()
        == running.config_to_get_to(intended).dump_simple()
    )
    assert workflow.running_config.dump() == running.dump()
    assert workflow.generated_config.dump() == intended.dump()


def test_apply_tags(
    wfr: WorkflowRemediation, tag_rules_ios: tuple[TagRule, ...]
) -> None:
    wfr.apply_remediation_tag_rules(tag_rules_ios)
    assert len(wfr.remediation_config.tags) > 0


def test_remediation_config_filtered_text(
    wfr: WorkflowRemediation,
    tag_rules_ios: tuple[TagRule, ...],
    remediation_config_with_safe_tags: str,
    remediation_config_without_tags: str,
) -> None:
    wfr.apply_remediation_tag_rules(tag_rules_ios)

    rem1 = wfr.remediation_config_filtered_text(set(), set())
    rem2 = wfr.remediation_config_filtered_text({"safe"}, set())

    assert rem1 != rem2
    assert rem1 == remediation_config_without_tags
    assert rem2 == remediation_config_with_safe_tags


def test_remediation_config_driver_mismatch() -> None:
    # Test to ensure ValueError is raised for mismatched drivers
    running_config = HConfig.from_text(Platform.CISCO_IOS, "dummy_config")
    generated_config = HConfig.from_text(Platform.JUNIPER_JUNOS, "dummy_config")

    with pytest.raises(
        IncompatibleDriverError,
        match=r"The running and generated configs must use the same driver.",
    ):
        WorkflowRemediation(running_config, generated_config)


def test_rollback_config_exists(wfr: WorkflowRemediation) -> None:
    # Check if rollback config is generated and accessible
    rollback_config = wfr.rollback_config
    assert rollback_config is not None
    assert len(rollback_config.children) > 0  # Ensure rollback config has content


def test_rollback_config_reverts_changes(wfr: WorkflowRemediation) -> None:
    # Test if rollback config correctly represents changes needed to revert generated to running
    rollback_config = wfr.rollback_config
    rollback_text = "\n".join(
        line.indented_text() for line in rollback_config.all_children_sorted()
    )
    expected_text = "no vlan 4\nno interface Vlan4\nvlan 3\n  name switch_mgmt_10.0.4.0/24\ninterface Vlan2\n  no mtu 9000\n  no ip access-group TEST in\n  shutdown\ninterface Vlan3\n  description switch_mgmt_10.0.4.0/24\n  ip address 10.0.4.1 255.255.0.0"
    assert rollback_text == expected_text


def test_remediation_transform_callbacks_applied() -> None:
    """Driver remediation_transform_callbacks run on the remediation config (#180)."""
    running_config = HConfig.from_text(Platform.CISCO_IOS, "hostname old\n")
    generated_config = HConfig.from_text(Platform.CISCO_IOS, "hostname new\n")

    def add_marker(remediation: HConfig) -> None:
        remediation.add_child("end")

    running_config.driver.rules.remediation_transform_callbacks.append(add_marker)
    workflow = WorkflowRemediation(running_config, generated_config)

    assert workflow.remediation_config.get_child(equals="end") is not None


def test_remediation_plugin_applied() -> None:
    """User plugins transform the remediation config (#181)."""

    class MarkerPlugin(RemediationPlugin):
        """Adds a marker line to every remediation."""

        @property
        def name(self) -> str:
            return "marker"

        def transform(self, remediation: HConfig) -> None:  # ruff:ignore[no-self-use]
            remediation.add_child("end")

    running_config = HConfig.from_text(Platform.CISCO_IOS, "hostname old\n")
    generated_config = HConfig.from_text(Platform.CISCO_IOS, "hostname new\n")
    plugin = MarkerPlugin()
    workflow = WorkflowRemediation(running_config, generated_config, plugins=(plugin,))

    assert workflow.remediation_config.get_child(equals="end") is not None
    assert not plugin.description


def test_plain_callable_plugin_applied() -> None:
    """plugins= accepts bare callables, not just RemediationPlugin instances."""
    running_config = HConfig.from_text(Platform.CISCO_IOS, "hostname old\n")
    generated_config = HConfig.from_text(Platform.CISCO_IOS, "hostname new\n")

    def add_marker(remediation: HConfig) -> None:
        remediation.add_child("end")

    workflow = WorkflowRemediation(
        running_config, generated_config, plugins=(add_marker,)
    )

    assert workflow.remediation_config.get_child(equals="end") is not None
