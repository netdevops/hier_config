"""Driver for Ruckus/Brocade FastIron (ICX) switches."""

from __future__ import annotations

from logging import getLogger
from typing import TYPE_CHECKING

from hier_config.models import Platform
from hier_config.platforms.driver_base import (
    HConfigDriverBase,
    HConfigDriverRules,
    load_platform_rules,
)
from hier_config.platforms.ruckus_fastiron.functions import (
    fastiron_expand_ports,
    fastiron_expand_vlans,
)

if TYPE_CHECKING:
    from hier_config.root import HConfig

logger = getLogger(__name__)

_MEMBERSHIP_KEYWORDS = ("tagged", "untagged")
_VLAN_LIST_COMMANDS = ("ip dhcp snooping vlan ", "ip arp inspection vlan ")


def _remove_stack_config(config: HConfig) -> None:
    """Drop stack provisioning from the tree so remediation never touches it.

    ``stack unit``/``stack enable``/``stack mac`` describe physical stack
    membership that is established once at build time.  Re-issuing any of it
    against a live stack can renumber or reload members, so the safe default is
    to treat it as out of scope rather than to diff it.
    """
    for child in tuple(config.get_children(startswith="stack ")):
        child.delete()


def _normalize_vlan_headers(config: HConfig) -> None:
    """Reduce a VLAN header to its id and carry the name as a child line.

    FastIron renders the name inline (`vlan 101 name USERS by port`) and renames
    by re-issuing that whole command, so the header is both the section selector
    and the rename command. Left as-is, a rename changes the header text and
    hier_config treats the section as brand new -- and marking the header
    idempotent instead breaks `future()`, which then keeps only the delta's
    children and drops the unchanged ones.

    Splitting the header into `vlan 101` plus a `vlan 101 name USERS by port`
    child keeps the section identity stable across a rename while leaving the
    rename itself a single remediation line. The child is a global command, so
    it applies correctly from inside the VLAN context where it is emitted.

    A config that also selects the VLAN bare somewhere else -- a template that
    emits `vlan 101` and `vlan 101 name USERS by port` as separate blocks --
    merges into the one section, rather than leaving two siblings for one VLAN
    that then diff against each other.
    """
    for vlan in tuple(config.get_children(re_search=r"^vlan \d+\s+\S")):
        words = vlan.text.split()
        header = f"{words[0]} {words[1]}"

        if existing := config.get_child(equals=header):
            existing.add_child(vlan.text, return_if_present=True)
            for child in vlan.children:
                existing.add_deep_copy_of(child, merged=True)
            vlan.delete()
            continue

        name_line = vlan.text
        vlan.text = header
        vlan.add_child(name_line, return_if_present=True)


def _expand_vlan_port_memberships(config: HConfig) -> None:
    """Split collapsed VLAN membership lines into one line per port.

    FastIron renders membership as a single collapsed line::

        vlan 101 name USERS by port
         tagged ethe 1/1/1 to 1/1/48 ethe 1/2/4

    Diffing that as one string means changing a single port rewrites the whole
    line, which momentarily removes every other port from the VLAN.  Expanding
    to one ``tagged ethe 1/1/1`` per port lets the diff engine emit exactly the
    ports that changed, and the expanded form is accepted verbatim by the CLI.

    A specification that does not parse cleanly is left untouched.
    """
    for vlan in config.get_children(startswith="vlan "):
        for membership in tuple(
            vlan.get_children(startswith=_MEMBERSHIP_KEYWORDS),
        ):
            words = membership.text.split()
            try:
                ports = fastiron_expand_ports(words[1:])
            except ValueError:
                logger.debug("leaving unparsable membership line %r", membership.text)
                continue
            if len(ports) == 1 and words[1] == "ethe" and len(words) == 3:
                continue
            for port in ports:
                vlan.add_child(f"{words[0]} ethe {port}", return_if_present=True)
            membership.delete()


def _expand_lag_port_membership(config: HConfig) -> None:
    """Split a collapsed LAG member list into one ``ports ethernet`` line each.

    FastIron accumulates repeated ``ports ethernet ...`` commands and renders
    the result collapsed (``ports ethernet 1/1/12 to 1/1/13``), so expanding at
    load time normalises both sides of the diff and lets a single member change
    show up as a single line instead of rewriting the whole member list.

    Note that the resulting ``no ports ethernet ...`` is only valid for a
    non-primary member and disables the port it removes; see the LAG note in
    the class docstring below.
    """
    for lag in config.get_children(startswith="lag "):
        for membership in tuple(lag.get_children(startswith="ports ")):
            words = membership.text.split()
            try:
                ports = fastiron_expand_ports(words[1:])
            except ValueError:
                logger.debug("leaving unparsable LAG member line %r", membership.text)
                continue
            if len(words) == 3 and words[1] == "ethernet":
                continue
            for port in ports:
                lag.add_child(f"ports ethernet {port}", return_if_present=True)
            membership.delete()


def _expand_vlan_lists(config: HConfig) -> None:
    """Split DHCP snooping and ARP inspection VLAN lists into one line per VLAN.

    FastIron 10.x merges the VLANs into ids and ranges::

        ip dhcp snooping vlan 10 20 100 to 102

    Diffing that as one string means changing a single VLAN negates the whole
    line, which disables the feature on every other VLAN in it. One line per
    VLAN lets the diff emit exactly the VLANs that changed, and the switch
    accepts that form as input, `no` included. FastIron 08.0.30 already
    renders one line per VLAN, so its configs pass through unchanged.

    A list that does not parse cleanly is left untouched.
    """
    for command in _VLAN_LIST_COMMANDS:
        for line in tuple(config.get_children(startswith=command)):
            words = line.text.removeprefix(command).split()
            try:
                vlans = fastiron_expand_vlans(words)
            except ValueError:
                logger.debug("leaving unparsable VLAN list %r", line.text)
                continue
            if len(words) == 1:
                continue
            for vlan in vlans:
                config.add_child(f"{command}{vlan}", return_if_present=True)
            line.delete()


class HConfigDriverRuckusFastIron(HConfigDriverBase):
    """Driver for Ruckus/Brocade FastIron switches (ICX series).

    Developed and verified against FastIron 08.0.30 on ICX 6450 (``S`` switch
    image) and ICX 6650 (``R`` router image), and against FastIron 10.0.20 on
    ICX 8200. The releases in between are not verified.

    Behaviour specific to this platform:

    * VLAN and LAG membership is normalised at load time to one line per port,
      because FastIron has no interface-level VLAN membership command and
      collapsed range lines cannot be diffed safely.
    * ``stack`` configuration is removed at load time and never remediated.
    * A VLAN header carries its name inline and doubles as the rename command,
      so it is normalised to ``vlan <id>`` with the name as a child. A LAG
      header is negated down to its name; a LAG cannot be renamed in place.
    * FastIron 10.x merges the VLANs of ``ip dhcp snooping vlan`` and
      ``ip arp inspection vlan`` into id lists, which are expanded at load time
      to one line per VLAN.
    * ``ip address`` is additive on an interface -- a second address in another
      subnet is added rather than replacing the first -- so addresses are
      diffed one line at a time and are not treated as idempotent.
    * IPv4 ACLs have no sequence numbers on 08.0.30, so an ACL whose body
      changed is negated and re-created rather than appended to. FastIron 10.x
      numbers the entries and accepts the same rebuild.
    * A VLAN membership line naming one member of a deployed LAG moves the
      whole LAG, and the device renders the result as the full range. Diffs
      stay consistent, but a single remediation line can move several ports.
    * A deployed LAG refuses to give up or change its primary port, so a
      membership change is a stateful sequence (``no deploy`` -> ``primary-port``
      -> ``no ports`` -> ``enable ethe`` -> ``deploy``) that cannot be
      synthesised from a diff: ``deploy`` is identical on both sides, and the
      disabled state a removed member is left in is not visible in the running
      config. Removing a member is valid only for a non-primary port and
      disables it. LAG changes should be tagged for manual handling.
      FastIron 10.x has neither ``deploy`` nor ``primary-port``: a LAG deploys
      when its first ports are added, and its members change one line at a time.

    Platform enum: ``Platform.RUCKUS_FASTIRON``.
    """

    platform = Platform.RUCKUS_FASTIRON

    @staticmethod
    def _instantiate_rules() -> HConfigDriverRules:
        """Load the canonical rules and attach this platform's post-load callbacks.

        The rules come from the JSON the Rust core embeds, so Python and
        Rust cannot drift apart. The callbacks stay here because the core
        does not own them; `hier_config.constructors` runs them after the
        parse. The rules target FastIron 08.0.30 and 10.0.20.

        Each ordering weight encodes a dependency the device enforces:

        * `no interface ethernet 1/1/1` clears the interface block
          (`port-name`, `port security`, `trust`, `dual-mode`) and the port
          then leaves `show running-config`, because FastIron omits default
          interfaces. VLAN membership lives in the `vlan` blocks and is not
          affected. Resets run first, so one cannot clobber interface settings
          applied earlier in the same push.
        * A deployed LAG refuses a membership or primary-port change, so an
          un-deploy/re-deploy pair wraps everything else in the section.
          hier_config cannot invent the pair when `deploy` is unchanged on both
          sides. See the LAG note in the class docstring.
        * Inside a LAG, members are added, the primary moves onto one of them,
          and the old members are dropped last. A primary port cannot be
          removed until it is demoted.
        * A port leaves its old untagged VLAN before it joins a new one.
          Otherwise the device answers "port ethe 1/1/1 are not member of
          default vlan".
        * A `mac filter-group` binding is removed before the filter it names,
          and a `mac filter` is created before the interfaces that bind it.
          FastIron guards the filter from both sides: it refuses a binding to a
          filter that does not exist ("filter 32 is not configured in the
          global table") and refuses to delete a filter that is still bound.
        * An ACL sorts the other way, ahead of the interfaces that bind it, so
          a new ACL exists before an `ip access-group` names it. The negation
          stays ahead of the body, so a rebuild re-creates the ACL rather than
          deletes it. The trade-off is that an ACL under deletion goes before
          the interface unbinds it, which leaves a dangling `ip access-group`
          for the rest of the push. FastIron permits that, unlike `mac filter`,
          and an unfiltered interface is the worse outcome.
        * `no vlan` runs last, because it also removes every port membership in
          that VLAN.

        The other rules record these platform facts:

        * A `show run` captured over SSH keeps the prompt echo, which the last
          `per_line_sub` rule strips.
        * The normalised VLAN header child is idempotent on every `vlan <id>`
          line, not only the named form. An unnamed VLAN normalises to a
          `vlan 20 by port` child, and `no vlan 20 by port` is a global command
          that deletes the VLAN and every port in it.
        * A LAG member description is keyed by the member port.
        * A `username` line is keyed by the user and a `radius-server host` line
          by the server: entering it again replaces it in place. An
          `snmp-server user` or an NTP `server` is not: the switch refuses a
          second line, so those are negated before they are added.
        * The idle timeout is stored as `console timeout` on 08.0.30 and as
          `cli timeout` on 10.x, so each has its own idempotent rule.
        * An IPv4 ACL has no sequence numbers on 08.0.30 and accepts appends
          only, so a changed body is rebuilt to keep the entry order.
        """
        return load_platform_rules(
            Platform.RUCKUS_FASTIRON,
            post_load_callbacks=[
                _remove_stack_config,
                _normalize_vlan_headers,
                _expand_vlan_port_memberships,
                _expand_lag_port_membership,
                _expand_vlan_lists,
            ],
        )
