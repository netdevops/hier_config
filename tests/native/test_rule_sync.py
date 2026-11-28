"""Driver-rule syncing from Python into the native tree.

Native operations re-read `driver.rules` before they run. Those reads are cheap
when nothing changed, but every supported way of changing the rules after a
tree was built must still take effect on the next operation.
"""

from __future__ import annotations

from typing import TYPE_CHECKING

import pytest

from hier_config import HConfig, Platform, WorkflowRemediation, get_hconfig
from hier_config.models import MatchRule, NegationDefaultWithRule
from hier_config.platforms.cisco_ios.driver import HConfigDriverCiscoIOS
from hier_config.platforms.driver_base import HConfigDriverRules

if TYPE_CHECKING:
    from collections.abc import Callable

RUNNING = "hostname r1\nspanning-tree mode rapid-pvst\n"
INTENDED = "hostname r1\n"
PLAIN = ("no spanning-tree mode rapid-pvst",)
DEFAULTED = ("default spanning-tree",)


def _default_rule() -> NegationDefaultWithRule:
    return NegationDefaultWithRule(
        match_rules=(MatchRule(startswith="spanning-tree"),),
        use="default spanning-tree",
    )


def _unrelated_rule() -> NegationDefaultWithRule:
    return NegationDefaultWithRule(
        match_rules=(MatchRule(startswith="unrelated"),),
        use="default unrelated",
    )


def _pair(driver: HConfigDriverCiscoIOS) -> tuple[HConfig, HConfig]:
    return get_hconfig(driver, RUNNING), get_hconfig(driver, INTENDED)


def _remediate(running: HConfig, intended: HConfig) -> tuple[str, ...]:
    return running.config_to_get_to(intended).dump_simple()


@pytest.fixture(name="serialisations")
def serialisations_fixture(monkeypatch: pytest.MonkeyPatch) -> list[None]:
    """Records every rule serialisation the native side asks for."""
    calls: list[None] = []
    original: Callable[..., str] = HConfigDriverRules.model_dump_json

    def counting(self: HConfigDriverRules, **kwargs: object) -> str:
        calls.append(None)
        return original(self, **kwargs)

    monkeypatch.setattr(HConfigDriverRules, "model_dump_json", counting)
    return calls


def test_unchanged_rules_are_not_reserialised(serialisations: list[None]) -> None:
    driver = HConfigDriverCiscoIOS()
    running, intended = _pair(driver)
    delta = running.config_to_get_to(intended)
    serialisations.clear()

    for _ in range(3):
        running.config_to_get_to(intended)
    running.future(delta)
    running.future_with_report(delta)
    copy = running.deep_copy()
    copy.config_to_get_to(intended)
    delta.config_to_get_to(intended)
    workflow = WorkflowRemediation(running, intended)
    _ = workflow.remediation_config
    _ = workflow.rollback_config

    assert serialisations == []


MUTATIONS: dict[str, tuple[Callable[[HConfigDriverRules], None], tuple[str, ...]]] = {
    "append": (lambda r: r.negate_with.append(_default_rule()), DEFAULTED),
    "insert": (lambda r: r.negate_with.insert(0, _default_rule()), DEFAULTED),
    "extend": (lambda r: r.negate_with.extend([_default_rule()]), DEFAULTED),
    "slice": (
        lambda r: r.negate_with.__setitem__(slice(None), [_default_rule()]),
        DEFAULTED,
    ),
    "same length item swap": (
        lambda r: r.negate_with.__setitem__(-1, _default_rule()),
        DEFAULTED,
    ),
    "remove": (lambda r: r.negate_with.remove(r.negate_with[-1]), PLAIN),
    "clear": (lambda r: r.negate_with.clear(), PLAIN),
}


@pytest.mark.parametrize("name", MUTATIONS)
def test_in_place_rule_edits_after_a_sync_take_effect(name: str) -> None:
    mutate, expected = MUTATIONS[name]
    driver = HConfigDriverCiscoIOS()
    # Start from a known rule so swaps, removals and clears have something to act on.
    start = _default_rule() if expected == PLAIN else _unrelated_rule()
    driver.rules.negate_with.append(start)
    running, intended = _pair(driver)
    before = _remediate(running, intended)
    assert before == (DEFAULTED if expected == PLAIN else PLAIN)

    mutate(driver.rules)

    assert _remediate(running, intended) == expected


def test_reassigned_rules_after_a_sync_take_effect() -> None:
    driver = HConfigDriverCiscoIOS()
    running, intended = _pair(driver)
    assert _remediate(running, intended) == PLAIN

    driver.rules = driver.rules.model_copy(
        update={"negate_with": [*driver.rules.negate_with, _default_rule()]}
    )

    assert _remediate(running, intended) == DEFAULTED


class _PrefixDriver(HConfigDriverCiscoIOS):
    prefix = "no "

    @property
    def negation_prefix(self) -> str:
        return self.prefix


def test_changed_negation_prefix_after_a_sync_takes_effect() -> None:
    driver = _PrefixDriver()
    running, intended = _pair(driver)
    assert _remediate(running, intended) == PLAIN

    driver.prefix = "undo "

    assert _remediate(running, intended) == ("undo spanning-tree mode rapid-pvst",)


def test_derived_trees_see_rule_edits_made_after_they_were_created() -> None:
    driver = HConfigDriverCiscoIOS()
    running, intended = _pair(driver)
    copy = running.deep_copy()
    roundtrip = intended.config_to_get_to(running)
    future = intended.future(roundtrip)
    assert _remediate(copy, intended) == PLAIN

    driver.rules.negate_with.append(_default_rule())

    for source in (copy, future):
        assert _remediate(source, intended) == DEFAULTED


def test_trees_sharing_a_driver_each_pick_up_an_edit() -> None:
    driver = HConfigDriverCiscoIOS()
    first, intended = _pair(driver)
    second = get_hconfig(driver, RUNNING)
    assert _remediate(first, intended) == _remediate(second, intended) == PLAIN

    driver.rules.negate_with.append(_default_rule())

    assert _remediate(first, intended) == _remediate(second, intended) == DEFAULTED


def test_fresh_stock_drivers_reuse_rules_already_read(
    serialisations: list[None],
) -> None:
    get_hconfig(HConfigDriverCiscoIOS(), RUNNING)
    serialisations.clear()

    running, intended = _pair(HConfigDriverCiscoIOS())
    get_hconfig(Platform.CISCO_IOS, RUNNING)

    assert serialisations == []
    assert _remediate(running, intended) == PLAIN


def test_a_fresh_driver_with_its_own_rule_is_read_in_full(
    serialisations: list[None],
) -> None:
    get_hconfig(HConfigDriverCiscoIOS(), RUNNING)
    serialisations.clear()
    driver = HConfigDriverCiscoIOS()
    driver.rules.negate_with.append(_default_rule())

    running, intended = _pair(driver)

    assert serialisations
    assert _remediate(running, intended) == DEFAULTED
    plain_running, plain_intended = _pair(HConfigDriverCiscoIOS())
    assert _remediate(plain_running, plain_intended) == PLAIN


def test_generic_platform_is_unaffected() -> None:
    running = get_hconfig(Platform.GENERIC, "a\n  b\n")
    intended = get_hconfig(Platform.GENERIC, "a\n")
    assert _remediate(running, intended) == ("a", "  no b")
