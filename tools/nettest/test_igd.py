#!/usr/bin/env python3
"""Unit tests of igd.py on canned answers, and against a fake gateway on 127.0.0.1 (no packet leaves the machine).

    python3 -I tools/nettest/test_igd.py
"""

import http.server
import os
import socket
import sys
import threading
import unittest

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
import igd  # noqa: E402

SSDP_ANSWER = (
    b"HTTP/1.1 200 OK\r\n"
    b"CACHE-CONTROL: max-age=120\r\n"
    b"ST: urn:schemas-upnp-org:device:InternetGatewayDevice:1\r\n"
    b"USN: uuid:0a0b0c0d-0000-1000-8000-aabbccddeeff::urn:schemas-upnp-org:device:InternetGatewayDevice:1\r\n"
    b"EXT:\r\n"
    b"SERVER: Linux/5.4 UPnP/1.0 MiniUPnPd/2.2\r\n"
    b"Location: http://192.0.2.1:5000/rootDesc.xml\r\n"
    b"\r\n"
)

DESCRIPTION = b"""<?xml version="1.0"?>
<root xmlns="urn:schemas-upnp-org:device-1-0">
 <specVersion><major>1</major><minor>0</minor></specVersion>
 %(base)s
 <device>
  <deviceType>urn:schemas-upnp-org:device:InternetGatewayDevice:1</deviceType>
  <serviceList>
   <service>
    <serviceType>urn:schemas-upnp-org:service:Layer3Forwarding:1</serviceType>
    <controlURL>/ctl/L3F</controlURL>
   </service>
  </serviceList>
  <deviceList>
   <device>
    <deviceType>urn:schemas-upnp-org:device:WANDevice:1</deviceType>
    <deviceList>
     <device>
      <deviceType>urn:schemas-upnp-org:device:WANConnectionDevice:1</deviceType>
      <serviceList>
       <service>
        <serviceType>urn:schemas-upnp-org:service:WANIPConnection:1</serviceType>
        <serviceId>urn:upnp-org:serviceId:WANIPConn1</serviceId>
        <controlURL>/ctl/IPConn</controlURL>
        <eventSubURL>/evt/IPConn</eventSubURL>
        <SCPDURL>/WANIPCn.xml</SCPDURL>
       </service>
       <service>
        <serviceType>urn:schemas-upnp-org:service:WANPPPConnection:1</serviceType>
        <controlURL>ctl/PPPConn</controlURL>
       </service>
      </serviceList>
     </device>
    </deviceList>
   </device>
  </deviceList>
 </device>
</root>
"""

ENTRY_ANSWER = b"""<?xml version="1.0"?>
<s:Envelope xmlns:s="http://schemas.xmlsoap.org/soap/envelope/"
 s:encodingStyle="http://schemas.xmlsoap.org/soap/encoding/"><s:Body>
<u:GetGenericPortMappingEntryResponse xmlns:u="urn:schemas-upnp-org:service:WANIPConnection:1">
<NewRemoteHost></NewRemoteHost><NewExternalPort>4001</NewExternalPort><NewProtocol>TCP</NewProtocol>
<NewInternalPort>4001</NewInternalPort><NewInternalClient>10.0.0.20</NewInternalClient>
<NewEnabled>1</NewEnabled><NewPortMappingDescription>rust-libp2p mapping</NewPortMappingDescription>
<NewLeaseDuration>3600</NewLeaseDuration>
</u:GetGenericPortMappingEntryResponse></s:Body></s:Envelope>"""


def fault(code, desc):
    return (
        '<?xml version="1.0"?>\r\n<s:Envelope xmlns:s="http://schemas.xmlsoap.org/soap/envelope/" '
        's:encodingStyle="http://schemas.xmlsoap.org/soap/encoding/"><s:Body><s:Fault>'
        "<faultcode>s:Client</faultcode><faultstring>UPnPError</faultstring><detail>"
        '<UPnPError xmlns="urn:schemas-upnp-org:control-1-0">'
        f"<errorCode>{code}</errorCode><errorDescription>{desc}</errorDescription>"
        "</UPnPError></detail></s:Fault></s:Body></s:Envelope>"
    ).encode()


def answer(action, st, fields):
    inner = "".join(f"<{k}>{v}</{k}>" for k, v in fields)
    return (
        '<?xml version="1.0"?>\r\n<s:Envelope xmlns:s="http://schemas.xmlsoap.org/soap/envelope/" '
        's:encodingStyle="http://schemas.xmlsoap.org/soap/encoding/"><s:Body>'
        f'<u:{action}Response xmlns:u="{st}">{inner}</u:{action}Response></s:Body></s:Envelope>'
    ).encode()


class Parsing(unittest.TestCase):
    def test_ssdp_answer(self):
        h = igd.parse_ssdp(SSDP_ANSWER)
        self.assertEqual(h["location"], "http://192.0.2.1:5000/rootDesc.xml")
        self.assertEqual(h["st"], "urn:schemas-upnp-org:device:InternetGatewayDevice:1")
        self.assertIn("MiniUPnPd", h["server"])
        # Bare newlines, and lower-case status lines, from sloppy routers.
        h2 = igd.parse_ssdp(SSDP_ANSWER.replace(b"\r\n", b"\n").replace(b"HTTP/1.1 200 OK", b"http/1.1 200 ok"))
        self.assertEqual(h2["location"], h["location"])

    def test_ssdp_not_an_answer(self):
        self.assertIsNone(igd.parse_ssdp(b"NOTIFY * HTTP/1.1\r\nLOCATION: http://x/\r\n\r\n"))
        self.assertIsNone(igd.parse_ssdp(b"HTTP/1.1 404 Not Found\r\nLOCATION: http://x/\r\n\r\n"))
        self.assertIsNone(igd.parse_ssdp(b"HTTP/1.1 200 OK\r\nST: x\r\n\r\n"))
        self.assertIsNone(igd.parse_ssdp(b""))

    def test_msearch(self):
        m = igd.msearch("urn:schemas-upnp-org:device:InternetGatewayDevice:1").decode()
        self.assertTrue(m.startswith("M-SEARCH * HTTP/1.1\r\n"))
        self.assertIn('MAN: "ssdp:discover"\r\n', m)
        self.assertTrue(m.endswith("\r\n\r\n"))
        self.assertNotIn("@", m)

    def test_description_with_urlbase(self):
        xml = DESCRIPTION % {b"base": b"<URLBase>http://192.0.2.1:5000/</URLBase>"}
        s = igd.parse_description(xml, "http://192.0.2.1:5000/rootDesc.xml")
        self.assertEqual(s, [
            {"service_type": "urn:schemas-upnp-org:service:WANIPConnection:1",
             "control_url": "http://192.0.2.1:5000/ctl/IPConn"},
            {"service_type": "urn:schemas-upnp-org:service:WANPPPConnection:1",
             "control_url": "http://192.0.2.1:5000/ctl/PPPConn"},
        ])

    def test_description_without_urlbase(self):
        xml = DESCRIPTION % {b"base": b""}
        s = igd.parse_description(xml, "http://192.0.2.1:49152/igd/desc.xml")
        self.assertEqual([x["control_url"] for x in s],
                         ["http://192.0.2.1:49152/ctl/IPConn", "http://192.0.2.1:49152/igd/ctl/PPPConn"])

    def test_soap_body(self):
        b = igd.soap_body("urn:schemas-upnp-org:service:WANIPConnection:1", "GetSpecificPortMappingEntry",
                          [("NewRemoteHost", ""), ("NewExternalPort", 4001), ("NewProtocol", "TCP")])
        a = igd.ET.fromstring(b)
        call = [e for e in a.iter() if igd.local(e.tag) == "GetSpecificPortMappingEntry"]
        self.assertEqual(len(call), 1)
        self.assertEqual(call[0].tag, "{urn:schemas-upnp-org:service:WANIPConnection:1}GetSpecificPortMappingEntry")
        self.assertEqual([(igd.local(c.tag), c.text or "") for c in call[0]],
                         [("NewRemoteHost", ""), ("NewExternalPort", "4001"), ("NewProtocol", "TCP")])
        # Values are escaped.
        b2 = igd.soap_body("urn:x", "A", [("V", "<&>")])
        self.assertIn(b"&lt;&amp;&gt;", b2)

    def test_entry_answer(self):
        e = igd.entry(igd.parse_response(ENTRY_ANSWER, "GetGenericPortMappingEntry"))
        self.assertEqual(e, {"remote_host": "", "external_port": 4001, "protocol": "TCP", "internal_port": 4001,
                             "internal_client": "10.0.0.20", "enabled": True,
                             "description": "rust-libp2p mapping", "lease": 3600})

    def test_fault(self):
        self.assertEqual(igd.parse_fault(fault(713, "SpecifiedArrayIndexInvalid")),
                         (713, "SpecifiedArrayIndexInvalid"))
        with self.assertRaises(igd.IGDError) as c:
            igd.parse_response(fault(714, "NoSuchEntryInArray"), "GetSpecificPortMappingEntry")
        self.assertEqual(c.exception.code, 714)
        self.assertIsNone(igd.parse_fault(b"not xml"))
        self.assertIsNone(igd.parse_fault(ENTRY_ANSWER))


class FakeGateway:
    """An IGD on 127.0.0.1: an SSDP responder (unicast) and an HTTP server with the description and the control
    URL."""

    ST = "urn:schemas-upnp-org:service:WANIPConnection:1"

    def __init__(self, mappings):
        self.mappings = mappings
        self.calls = []
        gw = self

        class H(http.server.BaseHTTPRequestHandler):
            def log_message(self, *a):
                pass

            def do_GET(self):
                if self.path != "/rootDesc.xml":
                    self.send_error(404)
                    return
                body = DESCRIPTION % {b"base": b""}
                self.send_response(200)
                self.send_header("Content-Type", "text/xml")
                self.send_header("Content-Length", str(len(body)))
                self.end_headers()
                self.wfile.write(body)

            def do_POST(self):
                data = self.rfile.read(int(self.headers["Content-Length"]))
                action = self.headers["SOAPAction"].strip('"').split("#")[1]
                gw.calls.append((self.path, action, self.headers.get("User-Agent")))
                args = {igd.local(e.tag): (e.text or "") for e in igd.ET.fromstring(data).iter()}
                status, body = 200, None
                if self.path != "/ctl/IPConn":
                    status, body = 500, fault(401, "Invalid Action")
                elif action == "GetExternalIPAddress":
                    body = answer(action, gw.ST, [("NewExternalIPAddress", "198.51.100.7")])
                elif action == "GetGenericPortMappingEntry":
                    i = int(args["NewPortMappingIndex"])
                    if i < len(gw.mappings):
                        body = answer(action, gw.ST, gw.fields(gw.mappings[i]))
                    else:
                        status, body = 500, fault(713, "SpecifiedArrayIndexInvalid")
                elif action == "GetSpecificPortMappingEntry":
                    m = [x for x in gw.mappings if x["port"] == int(args["NewExternalPort"])
                         and x["proto"] == args["NewProtocol"]]
                    if m:
                        f = [x for x in gw.fields(m[0]) if x[0] not in
                             ("NewRemoteHost", "NewExternalPort", "NewProtocol")]
                        body = answer(action, gw.ST, f)
                    else:
                        status, body = 500, fault(714, "NoSuchEntryInArray")
                else:
                    status, body = 500, fault(401, "Invalid Action")
                self.send_response(status)
                self.send_header("Content-Type", 'text/xml; charset="utf-8"')
                self.send_header("Content-Length", str(len(body)))
                self.end_headers()
                self.wfile.write(body)

        self.http = http.server.ThreadingHTTPServer(("127.0.0.1", 0), H)
        self.location = f"http://127.0.0.1:{self.http.server_port}/rootDesc.xml"
        self.udp = socket.socket(socket.AF_INET, socket.SOCK_DGRAM)
        self.udp.bind(("127.0.0.1", 0))
        self.udp_addr = self.udp.getsockname()
        self.searches = []
        threading.Thread(target=self.http.serve_forever, daemon=True).start()
        threading.Thread(target=self.ssdp, daemon=True).start()

    @staticmethod
    def fields(m):
        return [("NewRemoteHost", ""), ("NewExternalPort", m["port"]), ("NewProtocol", m["proto"]),
                ("NewInternalPort", m["port"]), ("NewInternalClient", m["client"]), ("NewEnabled", 1),
                ("NewPortMappingDescription", m["desc"]), ("NewLeaseDuration", 0)]

    def ssdp(self):
        while True:
            try:
                data, src = self.udp.recvfrom(65535)
            except OSError:
                return
            self.searches.append(data)
            if b"InternetGatewayDevice:1" in data:
                self.udp.sendto(SSDP_ANSWER.replace(b"http://192.0.2.1:5000/rootDesc.xml",
                                                    self.location.encode()), src)

    def close(self):
        self.http.shutdown()
        self.http.server_close()
        self.udp.close()


class AgainstFakeGateway(unittest.TestCase):
    def setUp(self):
        self.gw = FakeGateway([
            {"port": 4001, "proto": "TCP", "client": "10.0.0.20", "desc": "rust-libp2p mapping"},
            {"port": 4001, "proto": "UDP", "client": "10.0.0.20", "desc": "rust-libp2p mapping"},
        ])

    def tearDown(self):
        self.gw.close()

    def test_discover_and_list(self):
        found = igd.discover(timeout=1.0, dest=self.gw.udp_addr)
        self.assertEqual([f["location"] for f in found], [self.gw.location])
        self.assertEqual(len(self.gw.searches), len(igd.SEARCH_TARGETS))
        gws = igd.gateways(timeout=1.0, dest=self.gw.udp_addr)
        self.assertEqual(len(gws), 1)
        ip = gws[0]["services"][0]
        self.assertEqual(ip["external_ip"], "198.51.100.7")
        self.assertEqual([(m["external_port"], m["protocol"], m["internal_client"]) for m in ip["mappings"]],
                         [(4001, "TCP", "10.0.0.20"), (4001, "UDP", "10.0.0.20")])
        # The PPP service of the description answers 401: noted, not raised.
        ppp = gws[0]["services"][1]
        self.assertIn("401", ppp["external_ip_error"])
        self.assertIn("401", ppp["mappings_error"])
        self.assertTrue(all(c[2] == igd.USER_AGENT for c in self.gw.calls))

    def test_specific(self):
        url = self.gw.location.replace("/rootDesc.xml", "/ctl/IPConn")
        m = igd.get_specific(url, FakeGateway.ST, 4001, "udp")
        self.assertEqual((m["internal_client"], m["protocol"], m["external_port"]), ("10.0.0.20", "UDP", 4001))
        self.assertIsNone(igd.get_specific(url, FakeGateway.ST, 4999, "TCP"))

    def test_mapping_gone(self):
        url = self.gw.location.replace("/rootDesc.xml", "/ctl/IPConn")
        self.gw.mappings.clear()
        self.assertEqual(igd.list_mappings(url, FakeGateway.ST), [])

    def test_no_gateway(self):
        # Nobody answers on this port: an empty list after the timeout.
        s = socket.socket(socket.AF_INET, socket.SOCK_DGRAM)
        s.bind(("127.0.0.1", 0))
        try:
            self.assertEqual(igd.gateways(timeout=0.5, dest=s.getsockname()), [])
        finally:
            s.close()


if __name__ == "__main__":
    unittest.main()
