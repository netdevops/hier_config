"""Tests for hier_config/constructors.py.

Indent-adjustment and banner-delimiter detection are implemented in the Rust
core, so their unit coverage lives in ``crates/hier_config_core/src/parser.rs``
(``test_adjust_indent`` and ``test_is_end_of_banner``). The banner behaviour
tests below still exercise those paths through the public loader.
"""

from collections.abc import Iterator
from pathlib import Path
from tempfile import NamedTemporaryFile
from typing import cast

import pytest

from hier_config import (
    get_hconfig_driver,
    get_hconfig_view,
)
from hier_config.constructors import (
    _load_from_string_lines,  # pyright: ignore[reportPrivateUsage]
)
from hier_config.exceptions import DriverNotFoundError, InvalidConfigError
from hier_config.models import Platform
from hier_config.platforms.arista_eos.view import HConfigViewAristaEOS
from hier_config.platforms.cisco_ios.driver import HConfigDriverCiscoIOS
from hier_config.platforms.cisco_ios.view import HConfigViewCiscoIOS
from hier_config.platforms.cisco_nxos.view import HConfigViewCiscoNXOS
from hier_config.platforms.cisco_xr.view import HConfigViewCiscoIOSXR
from hier_config.platforms.hp_procurve.view import HConfigViewHPProcurve
from hier_config.root import HConfig


def test_get_hconfig_driver_unsupported_platform() -> None:
    """Test DriverNotFoundError when platform is not supported (lines 49-50)."""
    with pytest.raises(
        DriverNotFoundError, match="Unsupported platform: invalid_platform"
    ):
        get_hconfig_driver("invalid_platform")


def test_get_hconfig_view_unsupported_platform() -> None:
    """Test DriverNotFoundError when the driver declares no view."""
    driver = get_hconfig_driver(Platform.FORTINET_FORTIOS)
    config = HConfig(driver=driver)
    with pytest.raises(
        DriverNotFoundError,
        match="No view registered for driver: HConfigDriverFortinetFortiOS",
    ):
        get_hconfig_view(config)


def test_get_hconfig_view_dispatches_on_driver_view_class() -> None:
    """Each built-in driver with a view resolves it via view_class (#187)."""
    for platform, view_cls in (
        (Platform.ARISTA_EOS, HConfigViewAristaEOS),
        (Platform.CISCO_IOS, HConfigViewCiscoIOS),
        (Platform.CISCO_NXOS, HConfigViewCiscoNXOS),
        (Platform.CISCO_XR, HConfigViewCiscoIOSXR),
        (Platform.HP_PROCURVE, HConfigViewHPProcurve),
    ):
        config = HConfig(driver=get_hconfig_driver(platform))
        view = get_hconfig_view(config)
        assert isinstance(view, view_cls)


def test_get_hconfig_view_inherited_by_driver_subclass() -> None:
    """A driver subclass inherits its parent's view_class (#187)."""

    class ExtendedIOSDriver(HConfigDriverCiscoIOS):
        """Driver subclass without its own view_class."""

    config = HConfig(driver=ExtendedIOSDriver())
    view = get_hconfig_view(config)

    assert isinstance(view, HConfigViewCiscoIOS)


def test_get_hconfig_view_custom_driver_view_class() -> None:
    """A user-defined driver can supply its own view via view_class (#187, #229)."""

    class CustomView(HConfigViewCiscoIOS):  # pylint: disable=too-few-public-methods
        """User-defined view."""

    class CustomDriver(HConfigDriverCiscoIOS):
        """User-defined driver registering its own view."""

        view_class = CustomView

    config = HConfig(driver=CustomDriver())
    view = get_hconfig_view(config)

    assert isinstance(view, CustomView)


def test_get_hconfig_from_path() -> None:
    """Test loading HConfig from a Path object (line 85)."""
    config_content = "hostname test\ninterface GigabitEthernet0/0\n description test"
    with NamedTemporaryFile(
        encoding="utf-8", mode="w", suffix=".conf", delete=False
    ) as tmpfile:
        tmpfile.write(config_content)
        tmpfile.flush()
        path = Path(tmpfile.name)

    driver = get_hconfig_driver(Platform.CISCO_IOS)
    result = HConfig.from_text(driver, path)
    hostname_child = result.get_child(startswith="hostname")
    try:
        assert hostname_child is not None
    finally:
        path.unlink()
    assert len(result.children) > 0


def test_get_hconfig_from_dump_with_depth_calculation() -> None:
    """Test depth calculation when loading from dump (lines 110, 116)."""
    config = """hostname router1
interface GigabitEthernet0/0
 description test
 ip address 10.0.0.1 255.255.255.0
 no shutdown
"""
    driver = get_hconfig_driver(Platform.CISCO_IOS)
    hconfig = HConfig.from_text(driver, config)

    dump = hconfig.dump()

    restored = HConfig.from_dump(driver, dump)
    hostname_child = restored.get_child(startswith="hostname")
    assert hostname_child is not None

    interface = None
    for child in restored.children:
        if child.text.startswith("interface"):
            interface = child
            break

    assert interface is not None
    assert len(interface.children) > 0
    assert interface.depth == 1
    for subchild in interface.children:
        assert subchild.depth == 2


def test_get_hconfig_fast_generic_load_with_string_conversion() -> None:
    """Test fast generic load with string conversion (line 129)."""
    config_lines = [
        "hostname router1",
        "interface GigabitEthernet0/0",
        " description test",
    ]
    result = HConfig.from_lines(Platform.GENERIC, config_lines)
    hostname_child = result.get_child(startswith="hostname")
    assert hostname_child is not None
    assert len(result.children) > 0


def test_get_hconfig_fast_load_with_string_conversion() -> None:
    """Test fast load with string conversion (line 129)."""
    config_lines = [
        "hostname router1",
        "interface GigabitEthernet0/0",
        " description test",
    ]
    driver = get_hconfig_driver(Platform.CISCO_IOS)
    result = HConfig.from_lines(driver, config_lines)
    hostname_child = result.get_child(startswith="hostname")
    assert hostname_child is not None
    assert len(result.children) > 0


def test_native_fast_load_does_not_probe_iterable_length() -> None:
    """The native iterable boundary consumes lines without calling __len__."""

    class Lines:
        """Track length probes on an otherwise ordinary iterable."""

        def __init__(self) -> None:
            self.length_calls = 0

        def __iter__(self) -> Iterator[str]:
            return iter(("hostname sw1",))

        def __len__(self) -> int:
            self.length_calls += 1
            return 1

    lines = Lines()
    config = HConfig(get_hconfig_driver(Platform.GENERIC))
    config._load_fast_native(lines, run_post_load=False)  # ruff: ignore[private-member-access] - test the native boundary
    assert lines.length_calls == 0
    assert config.dump_simple() == ("hostname sw1",)


def test_load_from_string_lines_with_banner_start() -> None:
    """Test banner start detection and handling (lines 237-253, 258-269)."""
    driver = get_hconfig_driver(Platform.CISCO_IOS)
    config = HConfig(driver=driver)

    config_text = """hostname router1
banner motd ^C
This is line 1
This is line 2
^C
interface GigabitEthernet0/0
"""
    _load_from_string_lines(config, config_text)

    banner_found = False
    for child in config.children:
        if child.text.startswith("banner motd"):
            banner_found = True
            assert "^C" in child.text
            break
    assert banner_found


def test_load_from_string_lines_with_empty_banner_line() -> None:
    """Test banner with empty lines (lines 237-253, 258-269)."""
    driver = get_hconfig_driver(Platform.CISCO_IOS)
    config = HConfig(driver=driver)

    config_text = """banner motd ^C
Line 1

Line 3
^C
"""
    _load_from_string_lines(config, config_text)

    banner_found = False
    for child in config.children:
        if child.text.startswith("banner motd"):
            banner_found = True
            break
    assert banner_found


def test_load_from_string_lines_with_banner_multiline_content() -> None:
    """Test banner with multiple lines of content (lines 237-253, 258-269)."""
    driver = get_hconfig_driver(Platform.CISCO_IOS)
    config = HConfig(driver=driver)

    config_text = """banner exec %
Welcome to the router
Unauthorized access is prohibited
Contact: admin@example.com
%
"""
    _load_from_string_lines(config, config_text)

    banner_found = False
    for child in config.children:
        if child.text.startswith("banner exec"):
            banner_found = True
            assert "%" in child.text
            break
    assert banner_found


def test_load_from_string_lines_with_incomplete_banner() -> None:
    """Test incomplete banner raises error (lines 301-302, 304-305)."""
    driver = get_hconfig_driver(Platform.CISCO_IOS)
    config = HConfig(driver=driver)

    config_text = """banner motd ^C
This is line 1
This is line 2
"""
    with pytest.raises(
        InvalidConfigError, match="we are still in a banner for some reason"
    ):
        _load_from_string_lines(config, config_text)


def test_load_from_string_lines_banner_with_same_line_delimiter() -> None:
    """Test banner with delimiter on same line (lines 258-269)."""
    driver = get_hconfig_driver(Platform.CISCO_IOS)
    config = HConfig(driver=driver)

    config_text = """banner motd ^C
Message
^C
interface GigabitEthernet0/0
"""
    _load_from_string_lines(config, config_text)

    banner_found = False
    for child in config.children:
        if child.text.startswith("banner motd"):
            banner_found = True
            break
    assert banner_found


def test_get_hconfig_from_dump_parent_depth_traversal() -> None:
    """Test parent depth calculation during dump loading (line 116)."""
    config = """hostname router1
router bgp 65000
 address-family ipv4
  network 10.0.0.0 mask 255.255.255.0
  neighbor 10.0.0.2 activate
"""
    driver = get_hconfig_driver(Platform.CISCO_IOS)
    hconfig = HConfig.from_text(driver, config)

    dump = hconfig.dump()
    restored = HConfig.from_dump(driver, dump)

    router_bgp = None
    for child in restored.children:
        if child.text.startswith("router bgp"):
            router_bgp = child
            break

    assert router_bgp is not None
    assert router_bgp.depth == 1

    if router_bgp.children:
        address_family = None
        for child in router_bgp.children:
            if child.text.startswith("address-family"):
                address_family = child
                break

        if address_family:
            assert address_family.depth == 2
            if address_family.children:
                for nested_child in address_family.children:
                    assert nested_child.depth == 3


def test_banner_detection_with_various_delimiters() -> None:
    """Test banner detection with different delimiter types (lines 258-269)."""
    driver = get_hconfig_driver(Platform.CISCO_IOS)
    config = HConfig(driver=driver)

    config_text = """banner login !
Unauthorized access prohibited
!
"""
    _load_from_string_lines(config, config_text)

    banner_found = False
    for child in config.children:
        if child.text.startswith("banner login"):
            banner_found = True
            assert "!" in child.text
            break
    assert banner_found


def test_banner_with_aruba_switch_quote_delimiter() -> None:
    """Test banner with quote delimiter for ArubaOS-Switch (line 265)."""
    driver = get_hconfig_driver(Platform.HP_PROCURVE)
    config = HConfig(driver=driver)

    config_text = """banner motd "
This is a message
"
"""
    _load_from_string_lines(config, config_text)

    banner_found = False
    for child in config.children:
        if child.text.startswith("banner motd"):
            banner_found = True
            break
    assert banner_found


def test_get_hconfig_from_dump_with_complex_nesting() -> None:
    """Test get_hconfig_from_dump with complex parent traversal (line 116)."""
    config = """hostname router1
interface GigabitEthernet0/0
 description test
router bgp 65000
 address-family ipv4
  network 10.0.0.0 mask 255.255.255.0
  network 192.168.0.0 mask 255.255.255.0
 address-family ipv6
  network 2001:db8::/32
interface GigabitEthernet0/1
 description another
"""
    driver = get_hconfig_driver(Platform.CISCO_IOS)
    hconfig = HConfig.from_text(driver, config)

    dump = hconfig.dump()

    restored = HConfig.from_dump(driver, dump)

    assert len(restored.children) > 0

    router_bgp = None
    for child in restored.children:
        if child.text.startswith("router bgp"):
            router_bgp = child
            break

    assert router_bgp is not None
    assert len(router_bgp.children) >= 2

    for af_child in router_bgp.children:
        if af_child.text.startswith("address-family"):
            assert len(af_child.children) >= 1


def test_xml_config_raises_invalid_config_error() -> None:
    """XML input is detected and rejected with a clear message (#232)."""
    xml_text = '<?xml version="1.0"?><config><system><name>r1</name></system></config>'
    with pytest.raises(InvalidConfigError, match="appears to be XML"):
        HConfig.from_text(Platform.CISCO_IOS, xml_text)


def test_json_config_raises_invalid_config_error() -> None:
    """JSON input is detected and rejected with a clear message (#232)."""
    json_text = '{"system": {"config": {"hostname": "r1"}}}'
    with pytest.raises(InvalidConfigError, match="appears to be JSON"):
        HConfig.from_text(Platform.CISCO_IOS, json_text)


def test_curly_brace_junos_config_still_parses() -> None:
    """Junos hierarchical (curly-brace) config is not misdetected as JSON (#232)."""
    junos_text = "system {\n    host-name r1;\n}\n"
    config = HConfig.from_text(Platform.JUNIPER_JUNOS, junos_text)
    assert config.get_child(equals="set system host-name r1") is not None


def test_json_via_from_lines_str_raises() -> None:
    """The str form of from_lines gets the same format guard as from_text (#232)."""
    json_text = '{"system": {"config": {"hostname": "r1"}}}'
    with pytest.raises(InvalidConfigError, match="appears to be JSON"):
        HConfig.from_lines(Platform.CISCO_IOS, json_text)


def test_xml_file_path_raises_invalid_config_error(tmp_path: Path) -> None:
    """A Path to an XML document gets the same guard as an XML string (#302)."""
    config_path = tmp_path / "config.xml"
    config_path.write_text(
        '<?xml version="1.0"?><config><system><name>r1</name></system></config>',
        encoding="utf-8",
    )
    with pytest.raises(InvalidConfigError, match="appears to be XML"):
        HConfig.from_text(Platform.CISCO_IOS, config_path)


def test_json_file_path_raises_invalid_config_error(tmp_path: Path) -> None:
    """A Path to a JSON document gets the same guard as a JSON string (#302)."""
    config_path = tmp_path / "config.json"
    config_path.write_text(
        '{"system": {"config": {"hostname": "r1"}}}', encoding="utf-8"
    )
    with pytest.raises(InvalidConfigError, match="appears to be JSON"):
        HConfig.from_text(Platform.CISCO_IOS, config_path)


def test_curly_brace_config_file_path_still_parses(tmp_path: Path) -> None:
    """A curly-brace CLI config file is not misdetected as JSON (#302)."""
    config_path = tmp_path / "config.conf"
    config_path.write_text("system {\n    host-name r1;\n}\n", encoding="utf-8")
    config = HConfig.from_text(Platform.JUNIPER_JUNOS, config_path)
    assert config.get_child(equals="set system host-name r1") is not None


def test_missing_config_file_path_raises_file_not_found(tmp_path: Path) -> None:
    """The structured guard defers a missing file to the native loader's error."""
    with pytest.raises(FileNotFoundError, match="No such file"):
        HConfig.from_text(Platform.CISCO_IOS, tmp_path / "absent.conf")


def test_non_utf8_config_file_path_raises_native_os_error(tmp_path: Path) -> None:
    """Non-UTF-8 files surface the native error, not UnicodeDecodeError."""
    config_path = tmp_path / "latin1.conf"
    config_path.write_bytes(b"\xff\xfehostname r1\n")
    with pytest.raises(OSError, match="valid UTF-8") as excinfo:
        HConfig.from_text(Platform.CISCO_IOS, config_path)
    assert excinfo.type is OSError


def test_bracket_prefixed_non_json_file_path_matches_text_load(
    tmp_path: Path,
) -> None:
    """A non-JSON bracket-prefixed file loads identically to the same string."""
    config_text = "[edit]\nset system host-name r1\n"
    config_path = tmp_path / "config.set"
    config_path.write_text(config_text, encoding="utf-8")
    from_path = HConfig.from_text(Platform.JUNIPER_JUNOS, config_path)
    from_string = HConfig.from_text(Platform.JUNIPER_JUNOS, config_text)

    assert from_path.to_lines() == from_string.to_lines()
    assert from_path.get_child(equals="set system host-name r1") is not None


def test_dump_round_trip_is_idempotent_for_collapsed_vlan_list() -> None:
    """A dump holds the post-callback tree, so reloading must not re-run them (#302).

    ``split_vlan_id_lists`` is not idempotent in placement: re-running it on an
    already-split tree (or on one it splits a second time) reorders the VLAN
    headers to the end of the config, so a dump round-trip that replayed the
    post-load callbacks would not reproduce the config it serialized.
    """
    config = HConfig.from_text(
        Platform.CISCO_IOS,
        "vlan 10,20\nhostname router1\ninterface Vlan10\n description users\n",
    )
    original = tuple(child.text for child in config.all_children())

    restored = HConfig.from_dump(Platform.CISCO_IOS, config.dump())
    assert tuple(child.text for child in restored.all_children()) == original

    again = HConfig.from_dump(Platform.CISCO_IOS, restored.dump())
    assert tuple(child.text for child in again.all_children()) == original


_SPLITLINES_TEXT = (
    "hostname a\rinterface b\u2028 description c\x0bntp server d\x85"
    "vlan e\r\n name f\x0cvlan g\x1c\x1d\x1e\u2029snmp h\n"
)


def test_from_lines_str_splits_on_every_str_splitlines_boundary() -> None:
    """A str given to from_lines splits exactly as ``str.splitlines()`` does."""
    from_str = HConfig.from_lines(Platform.CISCO_IOS, _SPLITLINES_TEXT)
    from_list = HConfig.from_lines(Platform.CISCO_IOS, _SPLITLINES_TEXT.splitlines())
    assert from_str.dump_simple() == from_list.dump_simple()
    assert from_str.get_child(equals="vlan e") is not None


def test_from_lines_str_subclass_is_not_converted_with_str() -> None:
    """A str subclass's ``__str__()`` override does not replace its text."""

    class _CustomString(str):  # ruff: ignore[subclass-builtin] - the subclass is the input under test
        __slots__ = ()

        def __str__(self) -> str:
            return "hostname converted"

    config = HConfig.from_lines(Platform.CISCO_IOS, _CustomString("hostname original"))

    assert config.to_lines() == ("hostname original",)


def test_from_lines_rejects_non_str_tuple_items() -> None:
    """Tuple items, which are borrowed rather than copied, must also be str."""
    # Deliberately mistyped input, as an untyped caller could pass.
    lines = cast("tuple[str, ...]", ("hostname r1", 3))
    with pytest.raises(TypeError, match="'int' object cannot be cast as 'str'"):
        HConfig.from_lines(Platform.CISCO_IOS, lines)


def test_native_fast_loader_splits_python_line_boundaries() -> None:
    text = "hostname a\rinterface b\u2028 description c\x0bntp server d\x85vlan e\r\n name f"
    expected = HConfig.from_lines(Platform.CISCO_IOS, text.splitlines())
    actual = HConfig(driver=get_hconfig_driver(Platform.CISCO_IOS))
    actual._load_fast_native(text, run_post_load=True)  # ruff: ignore[private-member-access] - test the native boundary
    assert actual.dump_simple() == expected.dump_simple()


def test_native_fast_loader_tuple_subclasses_and_surrogates() -> None:
    class Line(str):  # ruff: ignore[subclass-builtin] - subclass behavior is under test
        """Force the general extraction path."""

        __slots__ = ()

    lines = ("interface a", Line(" description d"), "hostname r1")
    expected = HConfig.from_lines(Platform.CISCO_IOS, list(lines)).dump_simple()
    actual = HConfig(driver=get_hconfig_driver(Platform.CISCO_IOS))
    actual._load_fast_native(lines, run_post_load=True)  # ruff: ignore[private-member-access] - test the native boundary
    assert actual.dump_simple() == expected

    rejected = HConfig(driver=get_hconfig_driver(Platform.CISCO_IOS))
    with pytest.raises(UnicodeEncodeError):
        rejected._load_fast_native(("hostname \ud800",), run_post_load=True)  # ruff: ignore[private-member-access] - test the native boundary
    assert not rejected.dump_simple()


def test_from_lines_subclass_iteration_and_splitlines() -> None:
    class CustomText(str):  # ruff: ignore[subclass-builtin] - subclass behavior is under test
        """Customize string splitting."""

        __slots__ = ()

        def splitlines(self, keepends: bool = False) -> list[str]:  # ruff: ignore[boolean-type-hint-positional-argument, boolean-default-value-positional-argument] - match str.splitlines
            ending = "\n" if keepends else ""
            return [f"{self.partition(' ')[0]} overridden{ending}"]

    class ReversedLines(list[str]):  # ruff: ignore[subclass-builtin] - subclass behavior is under test
        """Reverse the list's iteration order."""

        def __iter__(self) -> Iterator[str]:
            return reversed(self)

    class ReversedTuple(tuple[str, ...]):
        """Reverse the tuple's iteration order."""

        __slots__ = ()

        def __iter__(self) -> Iterator[str]:
            return reversed(self)

    class CustomTextWithList(str):  # ruff: ignore[subclass-builtin] - subclass behavior is under test
        """Return a list subclass from the splitter."""

        __slots__ = ()

        def splitlines(self, keepends: bool = False) -> list[str]:  # ruff: ignore[boolean-type-hint-positional-argument, boolean-default-value-positional-argument] - match str.splitlines
            ending = "\n" if keepends else ""
            return ReversedLines(
                [f" description d{ending}", f"interface {self}{ending}"]
            )

    assert HConfig.from_lines(
        Platform.CISCO_IOS, CustomText("hostname ignored")
    ).to_lines() == ("hostname overridden",)
    config = HConfig.from_lines(
        Platform.CISCO_IOS, ReversedLines([" description d", "interface a"])
    )
    assert config.dump_simple() == ("interface a", "  description d")
    config = HConfig.from_lines(Platform.CISCO_IOS, CustomTextWithList("a"))
    assert config.dump_simple() == ("interface a", "  description d")
    config = HConfig.from_lines(
        Platform.CISCO_IOS, ReversedTuple((" description d", "interface a"))
    )
    assert config.dump_simple() == ("interface a", "  description d")


def test_from_lines_iterables_and_invalid_items() -> None:
    lines = ("interface a", " description é", "hostname r1")
    expected = HConfig.from_lines(Platform.CISCO_IOS, list(lines)).dump_simple()
    assert HConfig.from_lines(Platform.CISCO_IOS, lines).dump_simple() == expected
    assert HConfig.from_lines(Platform.CISCO_IOS, iter(lines)).dump_simple() == expected
    assert HConfig.from_lines(Platform.GENERIC, ("banner a\nb",)).dump_simple() == (
        "banner a b",
    )
    for bad in (["hostname r1", 3], ("hostname r1", 3)):
        with pytest.raises(TypeError):
            HConfig.from_lines(Platform.CISCO_IOS, cast("list[str]", bad))
