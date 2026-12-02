#!/usr/bin/env python3
"""A small UPnP IGD client (stdlib only) that lists a router's port mappings: SSDP discovery, the device description,
then GetExternalIPAddress, GetGenericPortMappingEntry and GetSpecificPortMappingEntry over SOAP. It only reads: it
never adds or deletes a mapping.

    python3 -I igd.py list [--timeout 3] [--location URL]...
    python3 -I igd.py get --location URL --port 4001 [--proto TCP]

Both print JSON. `list` prints {"gateways": [...]}, empty when no gateway answered.
"""

import argparse
import json
import re
import socket
import sys
import time
import urllib.error
import urllib.parse
import urllib.request
import xml.etree.ElementTree as ET
from xml.sax.saxutils import escape

SSDP_ADDR = ("239.255.255.250", 1900)
SEARCH_TARGETS = (
    "urn:schemas-upnp-org:device:InternetGatewayDevice:1",
    "urn:schemas-upnp-org:device:InternetGatewayDevice:2",
    "urn:schemas-upnp-org:service:WANIPConnection:1",
    "urn:schemas-upnp-org:service:WANIPConnection:2",
    "urn:schemas-upnp-org:service:WANPPPConnection:1",
)
WAN_PREFIXES = ("urn:schemas-upnp-org:service:WANIPConnection:", "urn:schemas-upnp-org:service:WANPPPConnection:")
USER_AGENT = "nettest-igd/1"
# Proxies never apply to a router on the LAN.
OPENER = urllib.request.build_opener(urllib.request.ProxyHandler({}))

# GetGenericPortMappingEntry past the end: 713 (SpecifiedArrayIndexInvalid); some routers answer 714 or 402.
END_OF_LIST = (713, 714, 402, 501)
NO_SUCH_ENTRY = 714

ENTRY_FIELDS = {
    "NewRemoteHost": "remote_host",
    "NewExternalPort": "external_port",
    "NewProtocol": "protocol",
    "NewInternalPort": "internal_port",
    "NewInternalClient": "internal_client",
    "NewEnabled": "enabled",
    "NewPortMappingDescription": "description",
    "NewLeaseDuration": "lease",
}


class IGDError(Exception):
    def __init__(self, code, desc):
        super().__init__(f"UPnP error {code}: {desc}" if code is not None else desc)
        self.code = code
        self.desc = desc


def local(tag):
    """An XML tag without its namespace."""
    return tag.rsplit("}", 1)[-1]


def msearch(st, mx=2):
    return (
        "M-SEARCH * HTTP/1.1\r\n"
        f"HOST: {SSDP_ADDR[0]}:{SSDP_ADDR[1]}\r\n"
        'MAN: "ssdp:discover"\r\n'
        f"MX: {mx}\r\n"
        f"ST: {st}\r\n"
        f"USER-AGENT: {USER_AGENT}\r\n"
        "\r\n"
    ).encode()


def parse_ssdp(data):
    """The headers of an SSDP search answer (names in lower case), or None when it is not a 200 answer with a
    LOCATION."""
    text = data.decode("utf-8", "replace")
    lines = re.split(r"\r?\n", text)
    if not lines or not re.match(r"HTTP/1\.[01]\s+200\b", lines[0].strip(), re.I):
        return None
    h = {}
    for ln in lines[1:]:
        if ":" in ln:
            k, v = ln.split(":", 1)
            h[k.strip().lower()] = v.strip()
    return h if h.get("location") else None


def discover(timeout=3.0, dest=SSDP_ADDR):
    """Gateways that answer an SSDP search within `timeout` seconds: [{location, st, server, from}], one per
    location."""
    s = socket.socket(socket.AF_INET, socket.SOCK_DGRAM, socket.IPPROTO_UDP)
    try:
        s.setsockopt(socket.IPPROTO_IP, socket.IP_MULTICAST_TTL, 2)
        s.bind(("", 0))
        sent = 0
        for st in SEARCH_TARGETS:
            try:
                s.sendto(msearch(st), dest)
                sent += 1
            except OSError:  # no route for multicast (no network): no gateway
                pass
        if not sent:
            return []
        end = time.time() + timeout
        found = {}
        while True:
            left = end - time.time()
            if left <= 0:
                break
            s.settimeout(left)
            try:
                data, src = s.recvfrom(65535)
            except (socket.timeout, TimeoutError):
                break
            h = parse_ssdp(data)
            if h and h["location"] not in found:
                found[h["location"]] = {"location": h["location"], "st": h.get("st"), "server": h.get("server"),
                                        "from": src[0]}
        return list(found.values())
    finally:
        s.close()


def fetch(url, timeout=5.0):
    req = urllib.request.Request(url, headers={"User-Agent": USER_AGENT})
    with OPENER.open(req, timeout=timeout) as r:
        return r.read()


def parse_description(xml_bytes, location):
    """The WAN connection services of a device description: [{service_type, control_url}], control URLs made
    absolute (against URLBase when the description has one, else the description's own URL)."""
    root = ET.fromstring(xml_bytes)
    base = location
    for el in root.iter():
        if local(el.tag) == "URLBase" and (el.text or "").strip():
            base = el.text.strip()
    out = []
    for svc in root.iter():
        if local(svc.tag) != "service":
            continue
        fields = {local(c.tag): (c.text or "").strip() for c in svc}
        st = fields.get("serviceType", "")
        if st.startswith(WAN_PREFIXES) and fields.get("controlURL"):
            out.append({"service_type": st, "control_url": urllib.parse.urljoin(base, fields["controlURL"])})
    return out


def soap_body(service_type, action, args=()):
    inner = "".join(f"<{k}>{escape(str(v))}</{k}>" for k, v in args)
    return (
        '<?xml version="1.0"?>\r\n'
        '<s:Envelope xmlns:s="http://schemas.xmlsoap.org/soap/envelope/" '
        's:encodingStyle="http://schemas.xmlsoap.org/soap/encoding/">'
        f'<s:Body><u:{action} xmlns:u="{escape(service_type)}">{inner}</u:{action}></s:Body></s:Envelope>'
    ).encode()


def parse_fault(xml_bytes):
    """(errorCode, errorDescription) of a SOAP fault, or None."""
    try:
        root = ET.fromstring(xml_bytes)
    except ET.ParseError:
        return None
    code = desc = fault = None
    for el in root.iter():
        n = local(el.tag)
        if n == "errorCode" and (el.text or "").strip():
            try:
                code = int(el.text.strip())
            except ValueError:
                pass
        elif n == "errorDescription":
            desc = (el.text or "").strip()
        elif n == "faultstring":
            fault = (el.text or "").strip()
    if code is None and desc is None and fault is None:
        return None
    return code, desc or fault or ""


def parse_response(xml_bytes, action):
    """The arguments of a SOAP answer to `action`: {name: text}. Raises IGDError on a fault."""
    root = ET.fromstring(xml_bytes)
    for el in root.iter():
        if local(el.tag) == action + "Response":
            return {local(c.tag): (c.text or "") for c in el}
    f = parse_fault(xml_bytes)
    if f:
        raise IGDError(*f)
    raise IGDError(None, f"no {action}Response in the answer")


def soap_call(control_url, service_type, action, args=(), timeout=5.0):
    req = urllib.request.Request(
        control_url,
        data=soap_body(service_type, action, args),
        method="POST",
        headers={
            "Content-Type": 'text/xml; charset="utf-8"',
            "SOAPAction": f'"{service_type}#{action}"',
            "User-Agent": USER_AGENT,
        },
    )
    try:
        with OPENER.open(req, timeout=timeout) as r:
            return parse_response(r.read(), action)
    except urllib.error.HTTPError as e:
        with e:
            f = parse_fault(e.read())
        if f:
            raise IGDError(*f) from None
        raise IGDError(None, f"HTTP {e.code}") from None


def entry(d):
    """A port mapping entry with plain names and types."""
    out = {}
    for k, v in d.items():
        name = ENTRY_FIELDS.get(k, k)
        v = v.strip()
        if name in ("external_port", "internal_port", "lease"):
            try:
                v = int(v)
            except ValueError:
                pass
        elif name == "enabled":
            v = v in ("1", "true", "yes")
        out[name] = v
    return out


def list_mappings(control_url, service_type, limit=1024, timeout=5.0):
    """Every port mapping, by index until the router says there is no more."""
    out = []
    for i in range(limit):
        try:
            d = soap_call(control_url, service_type, "GetGenericPortMappingEntry", [("NewPortMappingIndex", i)],
                          timeout)
        except IGDError as e:
            if e.code in END_OF_LIST or e.code is None:
                break
            raise
        out.append(entry(d))
    return out


def get_specific(control_url, service_type, external_port, protocol="TCP", remote_host="", timeout=5.0):
    """The mapping of one external port, or None."""
    args = [("NewRemoteHost", remote_host), ("NewExternalPort", external_port), ("NewProtocol", protocol.upper())]
    try:
        d = soap_call(control_url, service_type, "GetSpecificPortMappingEntry", args, timeout)
    except IGDError as e:
        if e.code == NO_SUCH_ENTRY:
            return None
        raise
    e = entry(d)
    e.update(external_port=int(external_port), protocol=protocol.upper(), remote_host=remote_host)
    return e


def external_ip(control_url, service_type, timeout=5.0):
    return soap_call(control_url, service_type, "GetExternalIPAddress", (), timeout).get("NewExternalIPAddress")


def gateway(location, timeout=5.0, mappings=True):
    """One gateway: its WAN services with their external address and mappings (errors noted, not raised)."""
    g = {"location": location, "services": []}
    try:
        services = parse_description(fetch(location, timeout), location)
    except (OSError, ET.ParseError, urllib.error.URLError) as e:
        g["error"] = f"description: {e}"
        return g
    for s in services:
        one = dict(s)
        try:
            one["external_ip"] = external_ip(s["control_url"], s["service_type"], timeout)
        except (OSError, IGDError, ET.ParseError) as e:
            one["external_ip_error"] = str(e)
        if mappings:
            try:
                one["mappings"] = list_mappings(s["control_url"], s["service_type"], timeout=timeout)
            except (OSError, IGDError, ET.ParseError) as e:
                one["mappings_error"] = str(e)
        g["services"].append(one)
    return g


def gateways(timeout=3.0, locations=None, dest=SSDP_ADDR):
    """Every gateway found (or given by its description URL), with its mappings."""
    found = [{"location": u} for u in locations] if locations else discover(timeout, dest)
    out = []
    for f in found:
        g = gateway(f["location"])
        g.update({k: v for k, v in f.items() if k != "location"})
        out.append(g)
    return out


def main(argv=None):
    ap = argparse.ArgumentParser(description=__doc__.split("\n\n")[0])
    sub = ap.add_subparsers(dest="cmd", required=True)
    a = sub.add_parser("list", help="gateways and their port mappings")
    a.add_argument("--timeout", type=float, default=3.0, help="seconds to wait for SSDP answers")
    a.add_argument("--location", action="append", help="a gateway's description URL (no SSDP search)")
    g = sub.add_parser("get", help="the mapping of one external port")
    g.add_argument("--location", required=True)
    g.add_argument("--port", type=int, required=True)
    g.add_argument("--proto", default="TCP")
    args = ap.parse_args(argv)
    if args.cmd == "list":
        print(json.dumps({"gateways": gateways(args.timeout, args.location)}, indent=1))
        return 0
    out = []
    for s in parse_description(fetch(args.location), args.location):
        out.append(dict(s, mapping=get_specific(s["control_url"], s["service_type"], args.port, args.proto)))
    print(json.dumps({"services": out}, indent=1))
    return 0


if __name__ == "__main__":
    sys.exit(main())
