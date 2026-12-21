"""Contracts for `merge()` and cross-tree `add_deep_copy_of()`.

Both run natively when copying between distinct trees. These tests pin the
observable result (structure, comments, tags, order weights and the Python
`Instance` records a merge leaves behind) and check it against the overridable
Python dispatch path that `HConfig` subclasses still take.
"""

from __future__ import annotations

import pytest

from hier_config import HConfig, HConfigChild, get_hconfig, get_hconfig_driver
from hier_config.exceptions import DuplicateChildError
from hier_config.models import Instance, Platform

InstanceRecord = tuple[int, tuple[str, ...], tuple[str, ...]]
NodeRecord = tuple[
    tuple[str, ...], int, tuple[str, ...], tuple[str, ...], tuple[InstanceRecord, ...]
]


def _source(hostname: str, extra: str) -> HConfig:
    config = get_hconfig(
        Platform.CISCO_IOS,
        f"hostname {hostname}\n"
        "interface Ethernet1\n"
        " description uplink\n"
        f" {extra}\n"
        "router bgp 65000\n"
        " neighbor 192.0.2.1 remote-as 65001\n",
    )
    interface = config.get_child(equals="interface Ethernet1")
    assert interface is not None
    interface.comments.add(f"from {hostname}")
    interface.order_weight = 7
    description = interface.get_child(equals="description uplink")
    assert description is not None
    description.tags_add(f"tag-{hostname}")
    return config


def _snapshot(config: HConfig) -> tuple[NodeRecord, ...]:
    return tuple(
        (
            tuple(child.path()),
            child.order_weight,
            tuple(sorted(child.comments)),
            tuple(sorted(child.tags)),
            tuple(
                (item.id, tuple(sorted(item.comments)), tuple(sorted(item.tags)))
                for item in child.instances
            ),
        )
        for child in config.all_children()
    )


def _interface(config: HConfig) -> HConfigChild:
    interface = config.get_child(equals="interface Ethernet1")
    assert interface is not None
    return interface


def test_merge_records_one_instance_per_source() -> None:
    first, second = _source("r1", "shutdown"), _source("r2", "mtu 9000")
    merged = get_hconfig(Platform.CISCO_IOS)

    assert merged.merge([first, second]) is merged

    interface = _interface(merged)
    assert [child.text for child in interface.children] == [
        "description uplink",
        "shutdown",
        "mtu 9000",
    ]
    assert interface.order_weight == 7
    assert set(interface.comments) == {"from r1", "from r2"}
    assert interface.instances == [
        Instance(
            id=id(first), comments=frozenset({"from r1"}), tags=frozenset({"tag-r1"})
        ),
        Instance(
            id=id(second), comments=frozenset({"from r2"}), tags=frozenset({"tag-r2"})
        ),
    ]
    description = interface.get_child(equals="description uplink")
    assert description is not None
    assert description.tags == frozenset({"tag-r1", "tag-r2"})
    assert [item.tags for item in description.instances] == [
        frozenset({"tag-r1"}),
        frozenset({"tag-r2"}),
    ]
    shutdown = interface.get_child(equals="shutdown")
    assert shutdown is not None
    assert [item.id for item in shutdown.instances] == [id(first)]
    assert "!2 instances" in interface.cisco_style_text(style="merged")


def test_merge_matches_the_overridable_python_path() -> None:
    calls: list[str] = []

    class TracingConfig(HConfig):
        """Overrides `add_deep_copy_of`, which forces the Python dispatch path."""

        def add_deep_copy_of(
            self, child_to_add: HConfigChild, *, merged: bool = False
        ) -> HConfigChild:
            calls.append(child_to_add.text)
            return super().add_deep_copy_of(child_to_add, merged=merged)

    first, second = _source("r1", "shutdown"), _source("r2", "mtu 9000")
    native = get_hconfig(Platform.CISCO_IOS)
    native.merge([first, second])
    traced = TracingConfig(get_hconfig_driver(Platform.CISCO_IOS))
    traced.merge([first, second])

    assert calls == [child.text for child in (*first.children, *second.children)]
    assert _snapshot(native) == _snapshot(traced)
    assert native.to_lines() == traced.to_lines()
    assert [
        child.cisco_style_text(style="merged") for child in native.all_children()
    ] == [child.cisco_style_text(style="merged") for child in traced.all_children()]


def test_merge_appends_to_instance_lists_already_read_from_python() -> None:
    first, second = _source("r1", "shutdown"), _source("r2", "mtu 9000")
    merged = get_hconfig(Platform.CISCO_IOS).merge(first)
    instances = _interface(merged).instances
    instances.append(Instance(id=1, comments=frozenset(), tags=frozenset({"manual"})))

    merged.merge(second)

    assert _interface(merged).instances is instances
    assert [item.id for item in instances] == [id(first), 1, id(second)]
    assert "!3 instances" in _interface(merged).cisco_style_text(style="merged")


def test_cross_tree_deep_copy_keeps_metadata_without_instances() -> None:
    source = _source("r1", "shutdown")
    target = get_hconfig(Platform.CISCO_IOS, "hostname target")

    copied = target.add_deep_copy_of(_interface(source))

    assert copied.parent is target
    assert copied.order_weight == 7
    assert set(copied.comments) == {"from r1"}
    assert [child.text for child in copied.children] == [
        "description uplink",
        "shutdown",
    ]
    assert all(not child.instances for child in target.all_children())
    description = copied.get_child(equals="description uplink")
    assert description is not None
    assert description.tags == frozenset({"tag-r1"})
    with pytest.raises(DuplicateChildError):
        target.add_deep_copy_of(_interface(source))


def test_deep_copy_into_a_child_and_within_one_tree() -> None:
    source = _source("r1", "shutdown")
    target = get_hconfig(Platform.CISCO_IOS, "interface Ethernet2")
    parent = target.get_child(equals="interface Ethernet2")
    assert parent is not None

    nested = parent.add_deep_copy_of(_interface(source), merged=True)

    assert tuple(nested.path()) == ("interface Ethernet2", "interface Ethernet1")
    assert [item.id for item in nested.instances] == [id(source)]

    bgp = source.get_child(equals="router bgp 65000")
    assert bgp is not None
    within = _interface(source).add_deep_copy_of(bgp)
    assert tuple(within.path()) == ("interface Ethernet1", "router bgp 65000")
    assert [child.text for child in within.children] == [
        "neighbor 192.0.2.1 remote-as 65001"
    ]


def test_merge_gives_every_node_its_own_instance_list() -> None:
    source = _source("r1", "shutdown")
    merged = get_hconfig(Platform.CISCO_IOS).merge(source)

    lists = [child.instances for child in merged.all_children()]
    assert len({id(items) for items in lists}) == len(lists)
    expected = {
        "description uplink": Instance(
            id=id(source), comments=frozenset(), tags=frozenset({"tag-r1"})
        ),
        "interface Ethernet1": Instance(
            id=id(source),
            comments=frozenset({"from r1"}),
            tags=frozenset({"tag-r1"}),
        ),
        "shutdown": Instance(id=id(source), comments=frozenset(), tags=frozenset()),
    }
    for child in merged.all_children():
        default = Instance(id=id(source), comments=frozenset(), tags=frozenset())
        assert child.instances == [expected.get(child.text, default)]

    lists[0].append(Instance(id=1, comments=frozenset(), tags=frozenset()))
    assert all(len(items) == 1 for items in lists[1:])


def test_equal_immutable_merge_instances_can_share_identity() -> None:
    source = get_hconfig(
        Platform.CISCO_IOS,
        "interface Ethernet1\n shutdown\n mtu 9000",
    )
    merged = get_hconfig(Platform.CISCO_IOS).merge(source)
    interface = _interface(merged)
    shutdown = interface.get_child(equals="shutdown")
    mtu = interface.get_child(equals="mtu 9000")
    assert shutdown is not None
    assert mtu is not None
    assert shutdown.instances is not mtu.instances
    assert shutdown.instances[0] is mtu.instances[0]
    assert shutdown.instances[0].comments == frozenset()
    assert shutdown.instances[0].tags == frozenset()


def test_merged_duplicate_siblings_keep_per_occurrence_instances() -> None:
    """Coalesced duplicate siblings keep one `Instance` per source occurrence."""
    source = HConfig.from_lines(Platform.CISCO_IOS, ())
    parent = source.add_child("interface Ethernet1")
    for label in ("first", "second"):
        child = parent.add_child("description duplicate", check_if_present=False)
        child.comments.add(label)
        child.tags_add(label)
    target = HConfig.from_lines(Platform.CISCO_IOS, ())

    copied = target.add_deep_copy_of(parent, merged=True)

    assert len(copied.children) == 1
    assert copied.children[0].instances == [
        Instance(
            id=id(source),
            comments=frozenset({label}),
            tags=frozenset({label}),
        )
        for label in ("first", "second")
    ]


def test_merge_honors_subclass_handle_moved_into_target() -> None:
    """Cross-tree `move()` of a child subclass keeps its merge dispatch."""
    calls: list[str] = []

    class TracingChild(HConfigChild):
        """Overrides `add_deep_copy_of` to confirm Python dispatch runs."""

        def add_deep_copy_of(
            self, child_to_add: HConfigChild, *, merged: bool = False
        ) -> HConfigChild:
            calls.append(child_to_add.text)
            return super().add_deep_copy_of(child_to_add, merged=merged)

    origin = get_hconfig(Platform.CISCO_IOS)
    moved = TracingChild(origin, "interface Ethernet1")
    target = get_hconfig(Platform.CISCO_IOS)
    moved.move(target)

    first = _source("r1", "shutdown")
    target.merge(first)
    assert calls == ["description uplink", "shutdown"]

    second = _source("r2", "mtu 9000")
    target.add_deep_copy_of(_interface(second), merged=True)
    assert calls == [
        "description uplink",
        "shutdown",
        "description uplink",
        "mtu 9000",
    ]
    assert [child.text for child in moved.children] == [
        "description uplink",
        "shutdown",
        "mtu 9000",
    ]
    assert [item.id for item in moved.instances] == [id(first), id(second)]


def test_merged_cross_tree_copy_records_instances_before_depth_error() -> None:
    """Partial merged copies failing at `MAX_TREE_DEPTH` record copied instances."""
    source = get_hconfig(Platform.GENERIC)
    parent: HConfig | HConfigChild = source
    for level in range(4):
        parent = parent.add_child(f"level {level}")
        parent.comments.add(f"parent {level}")
        leaf = parent.add_child(f"leaf {level}")
        leaf.comments.add(f"comment {level}")
        leaf.tags_add(f"tag {level}")

    target = get_hconfig(Platform.GENERIC)
    deep: HConfig | HConfigChild = target
    for level in range(1_000 - 3):
        deep = deep.add_child(f"d{level}")

    top = source.get_child(equals="level 0")
    assert top is not None
    with pytest.raises(RecursionError, match="1000"):
        deep.add_deep_copy_of(top, merged=True)

    copied = list(deep.all_children())
    copied_texts = {child.text for child in copied}
    assert copied_texts == {
        "level 0",
        "leaf 0",
        "level 1",
        "leaf 1",
        "level 2",
    }
    source_nodes = {child.text: child for child in source.all_children()}
    for child in copied:
        origin = source_nodes[child.text]
        assert child.instances == [
            Instance(
                id=id(source),
                comments=frozenset(origin.comments),
                tags=origin.tags,
            )
        ]
