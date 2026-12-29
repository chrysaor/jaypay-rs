#!/usr/bin/env python3
import glob
import json
import os
import re
import subprocess
import sys
from xml.sax.saxutils import escape

import service_images

DIAGRAM_DIR = os.path.join("docs", "diagrams")
SERVICES_DOC = os.path.join("docs", "services.md")
OBSERVABILITY_DOC = os.path.join("docs", "observability.md")
ERRORS_DOC = os.path.join("docs", "errors.md")
CONTRACT_DOC = os.path.join("docs", "api-contract.md")
CALLS_FILE = os.path.join("deploy", "envs", "local", "network-policy", "calls.yaml")

CALL_PURPOSES = {
    ("banking-service", "membership-service"): "member check",
    ("banking-service", "money-service"): "payout receipt",
    ("banking-service", "remittance-service"): "transfer proof",
    ("money-service", "membership-service"): "member check",
    ("money-service", "banking-service"): "registered account",
    ("remittance-service", "membership-service"): "sender and receiver check",
    ("remittance-service", "banking-service"): "account check, firm banking",
    ("remittance-service", "money-service"): "wallet debit, credit, refund",
    ("payment-service", "membership-service"): "payer and merchant check",
    ("payment-service", "money-service"): "wallet debit",
    ("wallet-service", "money-service"): "top-up steps",
    ("wallet-service", "membership-service"): "member check",
    ("wallet-service", "banking-service"): "account check, charge, refund",
    ("payment-service", "banking-service"): "merchant account, firm banking",
    ("money-aggregation-service", "membership-service"): "members by address",
    ("money-aggregation-service", "money-service"): "balances",
    ("money-query-service", "membership-service"): "member address",
    ("membership-service", "banking-service"): "account of a member of before",
}
TOPIC_PURPOSES = {
    "jaypay.flow.events": "one record for each flow step",
    "jaypay.wallet.recharged": "one record for each credited top-up",
    "jaypay.ledger.entries": "one record for each posted entry",
}
PRODUCERS = {
    "FlowStepEvent {": "jaypay.flow.events",
    "RechargeNotices": "jaypay.wallet.recharged",
    "LedgerFacts": "jaypay.ledger.entries",
}
CONSUMERS = {
    "consume_steps": "jaypay.flow.events",
    "consume_wallet_recharges": "jaypay.wallet.recharged",
    "consume_ledger_entries": "jaypay.ledger.entries",
}
SITE_ROLES = {"frontend-web": "customer site", "frontend-admin": "admin console", "frontend-partner": "partner test site", "frontend-settlement": "settlement site",
              "frontend-shop": "demo shop", "frontend-developers": "developer site"}
GATEWAY = "gateway"
GATEWAY_VALUES = os.path.join("deploy", "charts", "gateway", "values.yaml")
GATEWAY_SITES = {"web": "customerSite", "admin": "adminConsole", "partner": "partnerSite", "settlement": "settlementSite"}
SITES_WITHOUT_SIGN_IN = {"shop": "shopSite", "developers": "developersSite"}
REQUEST_PATH = "request-path.svg"
KAFKA = "kafka.svg"
OVERVIEW = "overview.svg"
ARCHITECTURE_DOC = os.path.join("docs", "system-reference.md")
COMPONENTS = ["keycloak", "postgres", "kafka", "vault", "otel-collector", "clickhouse", "prometheus", "alertmanager", "grafana"]
FLOW_SERVICES = ["money-service", "payment-service", "remittance-service", "wallet-service"]
FLOW_CALL_ADAPTERS = ["banking.rs", "ledger.rs", "money.rs", "money/batches.rs", "membership.rs"]
FLOW_CALL_ROUTE = re.compile(r'"(/(?:banking|money|ledger|memberships)(?:/[^"]*)?)"')
FAILURE_PATHS = "## Failure paths between services"
FLOW_STEP_SERIES = "#### The series of jaypay_flow_steps_total"
FLOW_OUTCOMES = {"SUCCEEDED", "IN_PROGRESS", "FAILED"}
REPEATED_SERIES = "### The series of jaypay_repeated_requests_total"
ERRORS_OF_SERVICES = "## Codes of the services"
ERRORS_OF_GATEWAY = "## Codes of the gateway"
ERROR_CODE = r"[A-Z][A-Z0-9]*(?:_[A-Z0-9]+)+"
DECISIONS_DIR = os.path.join("docs", "decisions")
DECISION_RECORD = re.compile(r"\d{4}-.+\.md$")
DECISIONS_AT_MOST = 100
ERROR_CODE_FORMS = [
    rf'error:\s*"({ERROR_CODE})"',
    rf'"error":\s*"({ERROR_CODE})"',
    rf'"({ERROR_CODE})",\s*(?:format!\(\s*)?"(?=[^"]* )[A-Z][^"\\]{{14,}}',
]
FINDING_RESOLUTIONS = {"CORRECTED_BY_THE_BANK", "MATCHED_LATER"}
REPEAT_ANSWERS = {"SAME_REQUEST", "OTHER_CONTENT"}
STORE_PURPOSES = {"vault": "email encryption key", "settlement-clickhouse": "copies for the reports"}
STORE_TITLES = {"vault": "Vault", "settlement-clickhouse": "ClickHouse"}
CLUSTER_STATE_DOC = os.path.join("docs", "cluster-state.md")
ENVIRONMENTS_DIR = os.path.join("deploy", "envs")
CHARTS_DIR = os.path.join("deploy", "charts")
DATA_CLAIM = "dependency.dataClaim"
DATA_CLAIM_HELPER = os.path.join(CHARTS_DIR, "dependency", "templates", "_helpers.tpl")
CLUSTER_STATE_COLUMNS = ["Environment", "Workload", "Volume", "What is in it", "What is lost with it, and who notices",
                         "Built again from", "Protected today by", "Issue"]

STYLE = """
.bg{fill:#ffffff}
.box{fill:#f6f8fa;stroke:#8c959f;stroke-width:1.2}
.t{fill:#1f2328;font-size:12.5px;font-weight:600;text-anchor:middle}
.s{fill:#59636e;font-size:11px;text-anchor:middle}
.l{font-size:11px}
.grid{stroke:#d1d9e0;stroke-width:1}
.frame{fill:none;stroke:#d1d9e0;stroke-width:1.2}
.cell{fill:#ddf4ff}
.blue{stroke:#0969da;fill:none;stroke-width:1.6}.bluef{fill:#0969da}.bluebox{fill:#ddf4ff;stroke:#0969da;stroke-width:1.4}
.orange{stroke:#bc4c00;fill:none;stroke-width:1.6}.orangef{fill:#bc4c00}.orangebox{fill:#fff1e5;stroke:#bc4c00;stroke-width:1.4}
.purple{stroke:#8250df;fill:none;stroke-width:1.6}.purplef{fill:#8250df}.purplebox{fill:#fbefff;stroke:#8250df;stroke-width:1.4}
.green{stroke:#1a7f37;fill:none;stroke-width:1.6}.greenf{fill:#1a7f37}.greenbox{fill:#dafbe1;stroke:#1a7f37;stroke-width:1.4}
.gray{stroke:#6e7781;fill:none;stroke-width:1.4}.grayf{fill:#59636e}
.dashed{stroke-dasharray:5 4}
@media (prefers-color-scheme: dark){
.bg{fill:#0d1117}
.box{fill:#161b22;stroke:#6e7681}.t{fill:#e6edf3}.s{fill:#9198a1}
.grid{stroke:#3d444d}.cell{fill:#0c2d6b}.frame{stroke:#3d444d}
.blue{stroke:#58a6ff}.bluef{fill:#58a6ff}.bluebox{fill:#0c2d6b;stroke:#58a6ff}
.orange{stroke:#f0883e}.orangef{fill:#f0883e}.orangebox{fill:#5a1e02;stroke:#f0883e}
.purple{stroke:#bc8cff}.purplef{fill:#bc8cff}.purplebox{fill:#2e1461;stroke:#bc8cff}
.green{stroke:#3fb950}.greenf{fill:#3fb950}.greenbox{fill:#04260f;stroke:#3fb950}
.gray{stroke:#8b949e}.grayf{fill:#9198a1}}
"""
FONT = "-apple-system,BlinkMacSystemFont,Segoe UI,Helvetica,Arial,sans-serif"


def read(path):
    with open(path, encoding="utf-8") as handle:
        return handle.read()


def text_width(text, size, bold):
    return len(text) * size * (0.58 if bold else 0.55)


class Svg:
    def __init__(self, width, height, title, description):
        self.width, self.height = width, height
        self.title, self.description = title, description
        self.items, self.segments, self.labels, self.boxes, self.problems = [], [], [], [], []

    def box(self, x, y, w, h, title, subtitle=None, cls="box", rx=8):
        self.items.append(f'<rect class="{cls}" x="{x:g}" y="{y:g}" width="{w:g}" height="{h:g}" rx="{rx}"/>')
        middle = y + h / 2
        title_y = middle + 4 if subtitle is None else middle - 3
        self.items.append(f'<text class="t" x="{x + w / 2:g}" y="{title_y:g}">{escape(title)}</text>')
        if subtitle is not None:
            self.items.append(f'<text class="s" x="{x + w / 2:g}" y="{middle + 13:g}">{escape(subtitle)}</text>')
        for text, size, bold in ((title, 12.5, True), (subtitle or "", 11, False)):
            if text_width(text, size, bold) > w - 8:
                self.problems.append(f"{self.title}: '{text}' does not fit its box of width {w:g}")
        self.boxes.append((x, y, x + w, y + h, title))

    def frame(self, x, y, w, h, title):
        self.items.append(f'<rect class="frame" x="{x:g}" y="{y:g}" width="{w:g}" height="{h:g}" rx="10"/>')
        self.label(x + 12, y + 18, title, "grayf", bold=True)

    def path(self, points, cls):
        d = f"M{points[0][0]:g} {points[0][1]:g}"
        for (x0, y0), (x1, y1) in zip(points, points[1:]):
            if x0 != x1 and y0 != y1:
                raise ValueError(f"{self.title}: segment {x0},{y0} to {x1},{y1} is not orthogonal")
            d += f" H{x1:g}" if y0 == y1 else f" V{y1:g}"
            self.segments.append((min(x0, x1), min(y0, y1), max(x0, x1), max(y0, y1)))
        self.items.append(f'<path class="{cls}" d="{d}"/>')

    def head(self, x, y, direction, cls):
        dx, dy = {"down": (0, -1), "up": (0, 1), "right": (-1, 0), "left": (1, 0)}[direction]
        bx, by = x + dx * 8, y + dy * 8
        px, py = -dy * 5, dx * 5
        self.items.append(f'<path class="{cls}" d="M{bx + px:g} {by + py:g} L{bx - px:g} {by - py:g} L{x:g} {y:g} Z"/>')

    def arrow(self, points, cls, head_cls, both=False):
        def direction(a, b):
            if a[0] == b[0]:
                return "down" if b[1] > a[1] else "up"
            return "right" if b[0] > a[0] else "left"

        self.path(points, cls)
        self.head(*points[-1], direction(points[-2], points[-1]), head_cls)
        if both:
            self.head(*points[0], direction(points[1], points[0]), head_cls)

    def label(self, x, y, text, cls, anchor="start", size=11, bold=False):
        width = text_width(text, size, bold)
        left = {"start": x, "middle": x - width / 2, "end": x - width}[anchor]
        weight = ' font-weight="600"' if bold else ""
        self.items.append(f'<text class="l {cls}" text-anchor="{anchor}" x="{x:g}" y="{y:g}"{weight}>{escape(text)}</text>')
        self.labels.append((left, y - size * 0.8, left + width, y + size * 0.25, text))

    def check_overlaps(self):
        def overlap(a, b):
            return a[0] < b[2] and b[0] < a[2] and a[1] < b[3] and b[1] < a[3]

        for label in self.labels:
            for segment in self.segments:
                if overlap(label, (segment[0] - 1, segment[1] - 1, segment[2] + 1, segment[3] + 1)):
                    self.problems.append(f"{self.title}: the label '{label[4]}' lies on a line")
            for box in self.boxes:
                if overlap(label, box):
                    self.problems.append(f"{self.title}: the label '{label[4]}' overlaps the box {box[4]}")
        for i, a in enumerate(self.labels):
            for b in self.labels[i + 1:]:
                if overlap(a, b):
                    self.problems.append(f"{self.title}: the labels '{a[4]}' and '{b[4]}' overlap")
        for i, a in enumerate(self.boxes):
            for b in self.boxes[i + 1:]:
                if overlap(a, b):
                    self.problems.append(f"{self.title}: the boxes {a[4]} and {b[4]} overlap")

    def render(self):
        self.check_overlaps()
        head = (
            f'<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 {self.width:g} {self.height:g}" '
            f'width="{self.width:g}" height="{self.height:g}" role="img" aria-labelledby="title desc" font-family="{FONT}">\n'
            f'<title id="title">{escape(self.title)}</title>\n<desc id="desc">{escape(self.description)}</desc>\n'
            f"<style>{STYLE}</style>\n"
            f'<rect class="bg" x="0" y="0" width="{self.width:g}" height="{self.height:g}" rx="12"/>'
        )
        return "\n".join([head, *self.items, "</svg>"]) + "\n"


def compose_services(root):
    result = subprocess.run(
        ["docker", "compose", "config", "--no-interpolate", "--format", "json"],
        cwd=os.path.join(root, "infra", "docker"), capture_output=True, text=True,
    )
    if result.returncode != 0:
        sys.exit(f"docker compose config failed:\n{result.stderr}")
    return json.loads(result.stdout)["services"]


def read_calls(path):
    calls, section, callee = set(), None, None
    for line in read(path).splitlines():
        if re.match(r"^[a-z]+:$", line):
            section = line[:-1]
        elif match := re.match(r"^  ([a-z0-9-]+):$", line):
            callee = match.group(1)
        elif (match := re.match(r"^    ([a-z0-9-]+): \[(.*)\]$", line)) and section == "calls":
            for caller in match.group(2).split(", "):
                calls.add((caller, callee, match.group(1)))
        elif (match := re.match(r"^  ([a-z0-9-]+): \[(.*)\]$", line)) and section == GATEWAY:
            for port in match.group(2).split(", "):
                calls.add((GATEWAY, match.group(1), port))
    return calls


def gateway_sites(root):
    text = read(os.path.join(root, GATEWAY_VALUES))
    listeners = dict(re.findall(r"^  ([a-z]+): (\d+)$", re.search(r"^listeners:\n((?:  .*\n)+)", text, re.MULTILINE).group(1), re.MULTILINE))
    sites = {}
    for listener, key in {**GATEWAY_SITES, **SITES_WITHOUT_SIGN_IN}.items():
        section = re.search(rf"^{key}:\n((?:  .*\n)+)", text, re.MULTILINE).group(1)
        services = re.search(r"^  services:\n((?:    .*\n)+)", section, re.MULTILINE)
        realm = re.search(r"^    paths: \[/realms/([a-z]+)/", section, re.MULTILINE)
        server = re.search(r"^  server: (\S+)$", section, re.MULTILINE)
        sites[listener] = {
            "port": listeners[listener],
            "site": re.search(r"^  site: (\S+)$", section, re.MULTILINE).group(1),
            "realm": realm.group(1) if realm else None,
            "server": server.group(1) if server else None,
            "services": sorted(re.findall(r"^    [a-z-]+: (\S+)$", services.group(1), re.MULTILINE)) if services else [],
        }
    return sites


def kafka_facts(root, name):
    source = os.path.join("backend", "services", name, "src")
    code = "".join(read(os.path.join(directory, file)) for directory, _, files in os.walk(os.path.join(root, source)) for file in sorted(files) if file.endswith(".rs"))
    if not code:
        return {"produces": set(), "consumes": set()}, [f"scripts/verify/check-docs.py: {name} is built in this repository, but {source} holds no Rust code to read its Kafka topics from"]
    facts = {"produces": {topic for call, topic in PRODUCERS.items() if call in code},
             "consumes": {topic for call, topic in CONSUMERS.items() if call in code}}
    return facts, [f"scripts/verify/check-docs.py: {name} names the Kafka topic {topic} in {source}, teach scripts/verify/check-docs.py whether it writes or reads it"
                   for topic in sorted(TOPIC_PURPOSES) if topic in code and topic not in facts["produces"] | facts["consumes"]]


def model(root):
    compose = compose_services(root)
    services = sorted(service_images.load(root))
    apps = [f"frontend-{app}" for app in sorted(os.listdir(os.path.join(root, "frontend", "apps")))]
    sites = apps
    workloads = services + sites + [GATEWAY]
    calls = read_calls(os.path.join(root, CALLS_FILE))
    http = {(a, b) for a, b, port in calls if port == "http" and a in workloads and b in workloads}
    facts = {}
    problems = []
    for name in services:
        facts[name], found = kafka_facts(root, name)
        problems += found
    info = {}
    for name in workloads:
        entry = compose.get(name, {})
        ports = entry.get("ports") or []
        env = entry.get("environment") or {}
        url = env.get("DATABASE_URL") or ""
        info[name] = {
            "port": ", ".join(port["published"] for port in ports) or None,
            "memory": entry.get("mem_limit"),
            "database": url.rsplit("/", 1)[1] if url.startswith("postgres:") else None,
            "calls": sorted(b for a, b in http if a == name),
            "called_by": sorted(a for a, b in http if b == name),
            "stores": sorted(b for a, b, _ in calls if a == name and b in STORE_PURPOSES),
        }
        if name in services:
            info[name].update(facts[name])
        if name not in compose:
            problems.append(f"{name}: compose.yaml has no service {name}")
    missing = sorted(http - set(CALL_PURPOSES) - {(a, b) for a, b in http if a in sites + [GATEWAY]})
    stale = sorted(set(CALL_PURPOSES) - http)
    problems += [f"scripts/verify/check-docs.py: {a} calls {b} in {CALLS_FILE}, add its purpose to CALL_PURPOSES" for a, b in missing]
    problems += [f"scripts/verify/check-docs.py: CALL_PURPOSES lists {a} calling {b}, which {CALLS_FILE} does not" for a, b in stale]
    problems += [f"compose.yaml has no service {name}, which the overview draws" for name in COMPONENTS if name not in compose]
    keycloak = compose.get("keycloak", {}).get("ports") or []
    if not keycloak:
        problems.append("compose.yaml: keycloak publishes no port")
    return {"services": services, "sites": sites, "edge": [GATEWAY], "gateway": gateway_sites(root), "info": info, "http": http,
            "keycloak_port": keycloak[0]["published"] if keycloak else None}, problems


def short(name):
    return name.removesuffix("-service")


def request_path(m):
    info = m["info"]
    web, admin, partner, settlement, shop, developers = (m["gateway"][key] for key in ("web", "admin", "partner", "settlement", "shop", "developers"))
    web_targets, admin_targets = set(web["services"]), set(admin["services"])
    row = request_order(m)
    box_w, gap, x0, side_w, right_w = 140, 12, 16, 150, 210
    row_width = x0 * 2 + len(row) * box_w + (len(row) - 1) * gap
    width, height = row_width + right_w + 90, 532
    cx = {name: x0 + i * (box_w + gap) + box_w / 2 for i, name in enumerate(row)}
    lane, top, sy, sh, web_bus, admin_bus = 30, 48, 234, 48, 148, 180
    middle, bottom, sign_in_y = top + 26, top + 52, top + 72
    svg = Svg(width, height, "JayPay request path",
              f"The gateway serves the customer site from {web['site']} on port {web['port']}, passes the sign-in of the realm {web['realm']} to Keycloak, "
              f"checks the customer token against the realm keys on every route but the sign-up, and forwards the API routes of its screens to "
              f"{', '.join(sorted(web_targets))}. On port {admin['port']} it serves the admin console from {admin['site']}, "
              f"passes the sign-in of the realm {admin['realm']} to Keycloak, checks the staff token and the role of every call against the realm keys, "
              f"and then forwards to {', '.join(sorted(admin_targets))}. On port {partner['port']} it serves the partner test site from "
              f"{partner['site']} and passes the sign-in of the realm {partner['realm']} to Keycloak. On port {settlement['port']} it serves the "
              f"settlement site from {settlement['site']}, passes the sign-in of the realm {settlement['realm']} to Keycloak, checks the staff token, "
              f"its role and its groups for the view of every call, and then forwards to {', '.join(settlement['services'])}. "
              f"On port {shop['port']} it serves the demo shop from {shop['site']} and forwards /api/ to {shop['server']}, which stands for the server "
              f"of a company outside JayPay: it opens and reads checkout sessions on port {web['port']} with its API key. "
              f"On port {developers['port']} it serves the developer site from {developers['site']}. Neither of the two has a sign-in.")

    def site_center(targets):
        return cx[row[round(sum(row.index(t) for t in targets) / len(targets) - 0.01)]]

    web_c, admin_c = site_center(web_targets), site_center(admin_targets)
    admin_c = min(x for x in [*cx.values(), admin_c] if x >= max(admin_c, web_c + 200 + gap))
    site_x = row_width - 16 - side_w
    keycloak_x = width - 16 - right_w
    keycloak_c = keycloak_x + right_w / 2
    svg.box(web_c - 100, top, 200, 52, GATEWAY, f"{SITE_ROLES[web['site']]}, port {web['port']}", "bluebox")
    svg.box(admin_c - 100, top, 200, 52, GATEWAY, f"{SITE_ROLES[admin['site']]}, port {admin['port']}", "orangebox")
    svg.box(x0, top, side_w, 52, web["site"], "static files")
    svg.arrow([(web_c - 100, middle), (x0 + side_w, middle)], "blue", "bluef")
    svg.label((web_c - 100 + x0 + side_w) / 2, middle - 8, "site", "bluef", "middle")
    svg.box(site_x, top, side_w, 52, admin["site"], "static files")
    svg.box(keycloak_x, top, right_w, 52, "keycloak", f"one realm per site, port {m['keycloak_port']}")
    svg.arrow([(admin_c + 100, middle), (site_x, middle)], "orange", "orangef")
    svg.label((admin_c + 100 + site_x) / 2, middle - 8, "site", "orangef", "middle")
    svg.path([(web_c + 60, top), (web_c + 60, lane), (keycloak_c - 40, lane)], "blue")
    svg.arrow([(keycloak_c - 40, lane), (keycloak_c - 40, top)], "blue", "bluef")
    svg.label(keycloak_c - 48, lane - 6, f"sign-in and keys, /realms/{web['realm']}/", "bluef", "end")
    svg.path([(admin_c + 80, bottom), (admin_c + 80, sign_in_y), (keycloak_c, sign_in_y)], "orange")
    svg.arrow([(keycloak_c, sign_in_y), (keycloak_c, bottom)], "orange", "orangef")
    svg.label(keycloak_c - 8, sign_in_y - 6, f"sign-in and keys, /realms/{admin['realm']}/", "orangef", "end")

    def drop_x(name, site):
        both = name in web_targets and name in admin_targets
        return cx[name] + (0 if not both else (-14 if site == "web" else 14))

    web_drops = sorted(drop_x(n, "web") for n in web_targets)
    admin_drops = sorted(drop_x(n, "admin") for n in admin_targets)
    svg.path([(web_c, bottom), (web_c, web_bus)], "blue")
    svg.path([(web_drops[0], web_bus), (web_drops[-1], web_bus)], "blue")
    for x in web_drops:
        svg.arrow([(x, web_bus), (x, sy)], "blue", "bluef")
    trunk = admin_c + 14 if admin_c + 14 in admin_drops else admin_c
    svg.path([(trunk, bottom), (trunk, admin_bus)], "orange")
    start = admin_drops[0]
    for x in [x for x in web_drops if admin_drops[0] < x < admin_drops[-1]] + [admin_drops[-1]]:
        end = x - 5 if x != admin_drops[-1] else x
        svg.path([(start, admin_bus), (end, admin_bus)], "orange")
        start = x + 5
    for x in admin_drops:
        svg.arrow([(x, admin_bus), (x, sy)], "orange", "orangef")
    svg.label(web_drops[0] + 8, web_bus - 8, "/api/<service>/", "bluef")
    svg.label(web_c + 8, web_bus - 8, "with a valid customer token, or to the sign-up", "bluef")
    svg.label(admin_drops[-1] - 8, admin_bus - 8, "forwarded when the staff token carries the role", "orangef", "end")
    for name in row:
        svg.box(cx[name] - box_w / 2, sy, box_w, sh, short(name), f"port {info[name]['port']}" if info[name]["port"] else None)
    bus_y = sy + sh + 40
    svg.box(keycloak_c - 100, sy, 200, sh, GATEWAY, f"{SITE_ROLES[partner['site']]}, port {partner['port']}", "purplebox")
    svg.arrow([(keycloak_c + 40, sy), (keycloak_c + 40, bottom)], "purple", "purplef")
    svg.label(keycloak_c + 34, (bottom + sy) / 2 + 4, f"sign-in, /realms/{partner['realm']}/", "purplef", "end")
    svg.box(keycloak_c - side_w / 2, bus_y + 30, side_w, sh, partner["site"], "static files")
    svg.arrow([(keycloak_c, sy + sh), (keycloak_c, bus_y + 30)], "purple", "purplef")
    svg.label(keycloak_c + 8, (sy + sh + bus_y + 30) / 2 + 4, "site", "purplef")
    settlement_c = cx[settlement["services"][0]]
    settlement_y = bus_y + 30
    svg.box(settlement_c - 100, settlement_y, 200, sh, GATEWAY, f"{SITE_ROLES[settlement['site']]}, port {settlement['port']}", "greenbox")
    svg.arrow([(settlement_c, settlement_y), (settlement_c, sy + sh)], "green", "greenf")
    svg.label(settlement_c + 8, (sy + sh + settlement_y) / 2 + 4, "forwarded when the role and a group open the view", "greenf")
    svg.box(settlement_c - 100 - 40 - side_w, settlement_y, side_w, sh, settlement["site"], "static files")
    svg.arrow([(settlement_c - 100, settlement_y + sh / 2), (settlement_c - 100 - 40, settlement_y + sh / 2)], "green", "greenf")
    svg.label(settlement_c - 120, settlement_y + sh / 2 - 8, "site", "greenf", "middle")
    outside = width - 8
    low = settlement_y + sh + 18
    svg.path([(settlement_c + 60, settlement_y + sh), (settlement_c + 60, low), (outside, low), (outside, top + 40)], "green")
    svg.arrow([(outside, top + 40), (keycloak_x + right_w, top + 40)], "green", "greenf")
    svg.label(outside - 8, low - 6, f"sign-in and keys, /realms/{settlement['realm']}/", "greenf", "end")
    outside_y = low + 40
    shop_x = x0 + side_w + 40
    server_x = shop_x + 200 + 60
    developers_x = server_x + right_w + 80
    svg.box(x0, outside_y, side_w, sh, shop["site"], "static files")
    svg.box(shop_x, outside_y, 200, sh, GATEWAY, f"{SITE_ROLES[shop['site']]}, port {shop['port']}")
    svg.arrow([(shop_x, outside_y + sh / 2), (x0 + side_w, outside_y + sh / 2)], "gray", "grayf")
    svg.label(shop_x - 20, outside_y + sh / 2 - 8, "site", "grayf", "middle")
    svg.box(server_x, outside_y, right_w, sh, shop["server"], "holds the API key of the shop")
    svg.arrow([(shop_x + 200, outside_y + sh / 2), (server_x, outside_y + sh / 2)], "gray", "grayf")
    svg.label(shop_x + 230, outside_y + sh / 2 - 8, "/api/", "grayf", "middle")
    svg.label(server_x, outside_y + sh + 18, f"opens and reads checkout sessions on port {web['port']}, as a company outside JayPay does", "grayf")
    svg.box(developers_x, outside_y, 200, sh, GATEWAY, f"{SITE_ROLES[developers['site']]}, port {developers['port']}")
    svg.box(developers_x + 240, outside_y, side_w + 20, sh, developers["site"], "static files")
    svg.arrow([(developers_x + 200, outside_y + sh / 2), (developers_x + 240, outside_y + sh / 2)], "gray", "grayf")
    svg.label(developers_x + 220, outside_y + sh / 2 - 8, "site", "grayf", "middle")
    svg.height = outside_y + sh + 18 + 16
    return svg


def overview(m):
    info = m["info"]
    sites = [m["gateway"][key] for key in {**GATEWAY_SITES, **SITES_WITHOUT_SIGN_IN}]
    classes = ["bluebox", "orangebox", "purplebox", "greenbox", "box", "box"]
    services = request_order(m)
    with_db = [s for s in services if info[s]["database"]]
    writers = [s for s in services if info[s]["produces"]]
    readers = [s for s in services if info[s]["consumes"]]
    vault_users = [s for s in services if "vault" in info[s]["stores"]]
    report_readers = [s for s in services if "settlement-clickhouse" in info[s]["stores"]]
    realms = ", ".join(dict.fromkeys(site["realm"] for site in sites if site["realm"]))
    width, margin, gap = 880, 16, 12
    svg = Svg(width, 520, "JayPay overview",
              f"A browser opens one of the {len(sites)} sites of the gateway: "
              + ", ".join(f"the {SITE_ROLES[site['site']]} on port {site['port']}" for site in sites)
              + f". The gateway serves the pages, sends the sign-in to Keycloak, which holds the realms {realms}, checks the token and forwards "
              f"the API calls to the {len(services)} services: {', '.join(services)}. {len(with_db)} of them use a PostgreSQL database of their own, "
              f"{len(writers)} write to Kafka and {len(readers)} read from it, and {', '.join(vault_users)} reads the {STORE_PURPOSES['vault']} from Vault. "
              f"A ClickHouse of its own copies payments, payouts and the ledger from PostgreSQL, and {', '.join(report_readers)} reads the "
              "reports of the settlement site from it. "
              "Every service sends logs and traces to the OpenTelemetry Collector, which stores them in ClickHouse, Prometheus scrapes the metrics "
              "and sends its alerts to Alertmanager, which delivers them to Slack and Discord, and Grafana shows all three.")
    inner = width - margin * 2
    site_w, key_w = 136, 160
    per_row = 3
    site_rows = -(-len(sites) // per_row)
    gate_w = 12 * 2 + site_w * per_row + gap * (per_row - 1)
    key_x = width - margin - key_w
    svg.box(margin + (gate_w - 220) / 2, 16, 220, 36, "browser")
    gate_y, gate_h = 80, 28 + site_rows * 46 + (site_rows - 1) * gap + 12
    svg.frame(margin, gate_y, gate_w, gate_h, GATEWAY)
    svg.arrow([(margin + gate_w / 2, 52), (margin + gate_w / 2, gate_y)], "gray", "grayf")
    for i, site in enumerate(sites):
        svg.box(margin + 12 + (i % per_row) * (site_w + gap), gate_y + 28 + (i // per_row) * (46 + gap), site_w, 46,
                SITE_ROLES[site["site"]], f"port {site['port']}", classes[i])
    svg.box(key_x, gate_y + 28, key_w, 46, "Keycloak", realms)
    svg.arrow([(margin + gate_w, gate_y + 51), (key_x, gate_y + 51)], "gray", "grayf")
    svg.label((margin + gate_w + key_x) / 2, gate_y + 43, "sign-in, keys", "grayf", "middle")
    columns = 4
    rows = -(-len(services) // columns)
    box_w, box_h = (inner - 24 - gap * (columns - 1)) / columns, 36
    services_y = gate_y + gate_h + 44
    services_h = 28 + rows * box_h + (rows - 1) * gap + 12
    svg.frame(margin, services_y, inner, services_h, f"{len(services)} services")
    svg.arrow([(margin + gate_w / 2, gate_y + gate_h), (margin + gate_w / 2, services_y)], "gray", "grayf")
    svg.label(margin + gate_w / 2 + 10, services_y - 18, "/api/<service>/, after the token check", "grayf")
    for i, name in enumerate(services):
        svg.box(margin + 12 + (i % columns) * (box_w + gap), services_y + 28 + (i // columns) * (box_h + gap), box_w, box_h, name)
    stores_y = services_y + services_h + 44
    stores = [("PostgreSQL", f"a database for each of {len(with_db)} services", 270, False),
              ("Kafka", f"{len(writers)} services write, {len(readers)} read", 200, True),
              ("Vault", STORE_PURPOSES["vault"], 170, False),
              ("ClickHouse", STORE_PURPOSES["settlement-clickhouse"], inner - 270 - 200 - 170 - gap * 3, False)]
    x = margin
    for title, subtitle, w, both in stores:
        svg.box(x, stores_y, w, 46, title, subtitle)
        svg.arrow([(x + w / 2, services_y + services_h), (x + w / 2, stores_y)], "gray", "grayf", both=both)
        x += w + gap
    watch_y = stores_y + 46 + 28
    svg.frame(margin, watch_y, inner, 86, "every service is observed")
    watch_gap = 36
    watch_w = (inner - 24 - 4 * watch_gap) / 5
    names = [("OTel Collector", "logs and traces"), ("ClickHouse", "stores them"), ("Grafana", "dashboards"),
             ("Prometheus", "scrapes metrics"), ("Alertmanager", "routes the alerts")]
    for i, (title, subtitle) in enumerate(names):
        svg.box(margin + 12 + i * (watch_w + watch_gap), watch_y + 28, watch_w, 46, title, subtitle)
    middle = watch_y + 51
    for i, toward_right in ((0, True), (1, True), (2, False), (3, True)):
        left, right = margin + 12 + i * (watch_w + watch_gap) + watch_w, margin + 12 + (i + 1) * (watch_w + watch_gap)
        svg.arrow([(left, middle), (right, middle)] if toward_right else [(right, middle), (left, middle)], "gray", "grayf")
    chat_y = watch_y + 86 + 28
    alertmanager_x = margin + 12 + 4 * (watch_w + watch_gap)
    svg.box(alertmanager_x, chat_y, watch_w, 46, "Slack, Discord", "webhooks")
    svg.arrow([(alertmanager_x + watch_w / 2, watch_y + 74), (alertmanager_x + watch_w / 2, chat_y)], "gray", "grayf")
    svg.height = chat_y + 46 + 16
    return svg


def service_calls(m):
    info = m["info"]
    edges = sorted((a, b) for a, b in m["http"] if a in m["services"])
    callers = [s for s in m["services"] if info[s]["calls"]]
    order = {name: i for i, name in enumerate(request_order(m))}
    callers.sort(key=lambda s: order.get(s, len(order)))
    callees = sorted({b for _, b in edges}, key=lambda s: (-len(info[s]["called_by"]), s))
    head_w, cell_w, cell_h, x0, y0 = 196, 200, 44, 16, 16
    width = x0 * 2 + head_w + cell_w * len(callees)
    height = y0 * 2 + cell_h * (len(callers) + 1)
    svg = Svg(width, height, "JayPay calls between services",
              " ".join(f"{a} calls {b} for {CALL_PURPOSES.get((a, b), "an unknown purpose")}." for a, b in edges))
    for j, callee in enumerate(callees):
        x = x0 + head_w + j * cell_w
        svg.items.append(f'<text class="t" x="{x + cell_w / 2:g}" y="{y0 + 26:g}">{escape(callee)}</text>')
    svg.items.append(f'<text class="s" x="{x0 + head_w / 2:g}" y="{y0 + 26:g}">caller, then the service it calls</text>')
    for i, caller in enumerate(callers):
        y = y0 + cell_h * (i + 1)
        svg.items.append(f'<text class="t" x="{x0 + 8:g}" y="{y + 26:g}" style="text-anchor:start">{escape(caller)}</text>')
        for j, callee in enumerate(callees):
            if (caller, callee) not in m["http"]:
                continue
            x = x0 + head_w + j * cell_w
            svg.items.append(f'<rect class="cell" x="{x + 3:g}" y="{y + 3:g}" width="{cell_w - 6:g}" height="{cell_h - 6:g}" rx="4"/>')
            lines = CALL_PURPOSES.get((caller, callee), "unknown").split(", ")
            lines = [", ".join(lines)] if text_width(", ".join(lines), 11, False) < cell_w - 16 else [lines[0] + ",", ", ".join(lines[1:])]
            for k, text in enumerate(lines):
                ty = y + cell_h / 2 + 4 + (k - (len(lines) - 1) / 2) * 13
                svg.label(x + cell_w / 2, ty, text, "bluef", "middle")
    for i in range(len(callers) + 2):
        y = y0 + cell_h * i
        svg.items.append(f'<path class="grid" d="M{x0:g} {y:g} H{width - x0:g}"/>')
    for j in range(len(callees) + 1):
        x = x0 + head_w + j * cell_w
        svg.items.append(f'<path class="grid" d="M{x:g} {y0:g} V{height - y0:g}"/>')
    return svg


def request_order(m):
    info = m["info"]
    web, admin = set(m["gateway"]["web"]["services"]), set(m["gateway"]["admin"]["services"])
    return sorted(web - admin) + sorted(web & admin) + sorted(admin - web)


def kafka(m):
    info = m["info"]
    topics = {}
    for service in m["services"]:
        for topic in info[service]["produces"]:
            topics.setdefault(topic, (set(), set()))[0].add(service)
        for topic in info[service]["consumes"]:
            topics.setdefault(topic, (set(), set()))[1].add(service)
    problems = [f"scripts/verify/check-docs.py: {t} is a Kafka topic, add its purpose to TOPIC_PURPOSES" for t in sorted(set(topics) - set(TOPIC_PURPOSES))]
    problems += [f"scripts/verify/check-docs.py: TOPIC_PURPOSES lists {t}, which no service writes" for t in sorted(set(TOPIC_PURPOSES) - set(topics))]
    problems += [f"scripts/verify/check-docs.py: the Kafka diagram expects at most one service to read {t}, found {sorted(readers)}"
                 for t, (writers, readers) in sorted(topics.items()) if len(readers) > 1]
    problems += [f"scripts/verify/check-docs.py: the Kafka diagram expects a service to write {t}, found none"
                 for t, (writers, readers) in sorted(topics.items()) if not writers]
    if problems:
        return None, problems
    pitch, box_h, top = 48, 36, 24
    left_x, left_w, topic_x, topic_w, right_x, right_w = 16, 210, 300, 250, 640, 180
    width = right_x + right_w + 16
    sections = [(t, [s for s in m["services"] if s in topics[t][0]], next(iter(topics[t][1]), None)) for t in sorted(topics)]
    rows = sum(len(producers) for _, producers, _ in sections) + len(sections) - 1
    height = top * 2 + pitch * (rows - 1) + box_h

    def y(row):
        return top + row * pitch + box_h / 2

    svg = Svg(width, height, "JayPay Kafka topics", " ".join(
        f"{', '.join(producers)} {'write' if len(producers) > 1 else 'writes'} {TOPIC_PURPOSES[topic]} to {topic}, "
        + (f"which {reader} reads." if reader else "which no service reads yet.") for topic, producers, reader in sections))
    bus = (left_x + left_w + topic_x) / 2
    first = 0
    for topic, producers, reader in sections:
        last = first + len(producers) - 1
        middle = (first + last) // 2
        for row, name in enumerate(producers, start=first):
            svg.box(left_x, top + row * pitch, left_w, box_h, name)
            if row != middle:
                svg.path([(left_x + left_w, y(row)), (bus, y(row))], "purple")
        if last > first:
            svg.path([(bus, y(first)), (bus, y(last))], "purple")
        svg.arrow([(left_x + left_w, y(middle)), (topic_x, y(middle))], "purple", "purplef")
        svg.box(topic_x, top + middle * pitch, topic_w, box_h, topic, cls="purplebox", rx=18)
        if reader:
            svg.arrow([(topic_x + topic_w, y(middle)), (right_x, y(middle))], "purple", "purplef")
            svg.box(right_x, top + middle * pitch, right_w, box_h, reader)
        svg.label(topic_x + topic_w / 2, top + middle * pitch - 6, TOPIC_PURPOSES[topic], "purplef", "middle")
        first = last + 2
    return svg, []


def storage(m):
    info = m["info"]
    with_db = [s for s in m["services"] if info[s]["database"]]
    store_users = [s for s in with_db if info[s]["stores"]]
    order = store_users + [s for s in with_db if s not in store_users]
    pitch, box_h, top = 48, 36, 24
    store_x, store_w, service_x, service_w, pg_x, pg_w = 16, 160, 330, 210, 690, 170
    width, height = pg_x + pg_w + 16, top * 2 + pitch * (len(order) - 1) + box_h

    def y(row):
        return top + row * pitch + box_h / 2

    svg = Svg(width, height, "JayPay data stores",
              " ".join(f"{s} uses the PostgreSQL database {info[s]['database']}." for s in order)
              + "".join(f" {s} reads the {STORE_PURPOSES['vault']} from Vault." for s in store_users if "vault" in info[s]["stores"])
              + "".join(f" {s} reads the {STORE_PURPOSES['settlement-clickhouse']} from a ClickHouse that copies them from PostgreSQL."
                        for s in store_users if "settlement-clickhouse" in info[s]["stores"]))
    for row, name in enumerate(order):
        svg.box(service_x, top + row * pitch, service_w, box_h, name)
        svg.arrow([(service_x + service_w, y(row)), (pg_x, y(row))], "gray", "grayf")
        svg.label((service_x + service_w + pg_x) / 2, y(row) - 6, info[name]["database"], "grayf", "middle")
    svg.box(pg_x, top, pg_w, height - top * 2, "PostgreSQL", "one database per service")
    for name in store_users:
        row = order.index(name)
        if len(info[name]["stores"]) > 1:
            svg.problems.append(f"storage.svg draws one store beside a service, and {name} reads {', '.join(info[name]['stores'])}")
        store = info[name]["stores"][0]
        svg.box(store_x, top + row * pitch, store_w, box_h, STORE_TITLES[store])
        svg.arrow([(service_x, y(row)), (store_x + store_w, y(row))], "gray", "grayf")
        svg.label((store_x + store_w + service_x) / 2, y(row) - 6, STORE_PURPOSES[store], "grayf", "middle")
    return svg


def diagrams(m):
    kafka_svg, problems = kafka(m)
    result = {OVERVIEW: overview(m), REQUEST_PATH: request_path(m), "service-calls.svg": service_calls(m)}
    if kafka_svg:
        result[KAFKA] = kafka_svg
    result["storage.svg"] = storage(m)
    rendered = {name: svg.render() for name, svg in result.items()}
    for svg in result.values():
        problems += svg.problems
    return rendered, {name: svg.description for name, svg in result.items()}, problems


def table_rows(text):
    rows = {}
    for line in text.splitlines():
        cells = [cell.strip() for cell in line.strip().strip("|").split("|")]
        if line.startswith("|") and len(cells) >= 2:
            rows[cells[0].strip("`")] = cells[1:]
    return rows


def names_in(cell, workloads):
    return sorted(set(re.findall(r"`([a-z0-9-]+)`", cell)) & set(workloads))


def expected_port(value):
    return value if value else "none"


def check_services_doc(root, m):
    path = os.path.join(root, SERVICES_DOC)
    if not os.path.exists(path):
        return [f"{SERVICES_DOC} is missing"]
    workloads = m["services"] + m["sites"] + m["edge"]
    sections = dict(re.findall(r"^## ([a-z0-9-]+)\n(.*?)(?=^## |\Z)", read(path), re.MULTILINE | re.DOTALL))
    problems = []
    for name in workloads:
        if name not in sections:
            problems.append(f"{SERVICES_DOC}: no section ## {name}")
            continue
        rows = table_rows(sections[name])
        info = m["info"][name]
        checks = {
            "Host port": (lambda cell: [", ".join(re.findall(r"`(\d+)`", cell)[:len((info["port"] or "x").split(", "))])] if not cell.startswith("none") else ["none"], [expected_port(info["port"])]),
            "Memory limit": (lambda cell: re.findall(r"`([0-9]+[a-z]*)`", cell)[:1], [info["memory"]]),
            "Calls": (lambda cell: names_in(cell, workloads), info["calls"]),
            "Called by": (lambda cell: names_in(cell, workloads), info["called_by"]),
        }
        for key, (parse, want) in checks.items():
            if key not in rows:
                problems.append(f"{SERVICES_DOC}: {name} has no row {key}")
            elif parse(rows[key][0]) != want:
                problems.append(f"{SERVICES_DOC}: {name}: {key} says {rows[key][0]}, the sources say {', '.join(want) or 'none'}")
    for name in sections:
        if name not in workloads:
            problems.append(f"{SERVICES_DOC}: section ## {name} names no service or site")
    return problems


def picture_problems(text, document, link, description):
    alt = re.search(rf"^!\[(.*)\]\({re.escape(link)}\)$", text, re.MULTILINE)
    return [] if alt and alt.group(1) == description else [
        f"{document}: the text of {link} differs from its description, which scripts/verify/check-docs.py draws:\n{description}"]


def check_system_reference(root, m, descriptions):
    text = read(os.path.join(root, ARCHITECTURE_DOC))
    alt_problems = picture_problems(text, ARCHITECTURE_DOC, f"{os.path.basename(DIAGRAM_DIR)}/{OVERVIEW}", descriptions[OVERVIEW])
    alt_problems += picture_problems(text, ARCHITECTURE_DOC,
                                     f"{os.path.basename(DIAGRAM_DIR)}/{REQUEST_PATH}", descriptions[REQUEST_PATH])
    if KAFKA in descriptions:
        alt_problems += picture_problems(text, ARCHITECTURE_DOC,
                                         f"{os.path.basename(DIAGRAM_DIR)}/{KAFKA}", descriptions[KAFKA])
    header = re.search(r"^\| Service \| (.*)\|$", text, re.MULTILINE)
    if not header:
        return alt_problems + [f"{ARCHITECTURE_DOC}: no table that starts with | Service |"]
    columns = [c.strip() for c in header.group(1).split("|")]
    if "Host port" not in columns:
        return alt_problems + [f"{ARCHITECTURE_DOC}: the Service table has no Host port column"]
    index = columns.index("Host port")
    rows = table_rows(text[header.start():])
    problems = alt_problems
    for name in m["services"] + m["sites"] + m["edge"]:
        row = rows.get(f"[{name}](services.md#{name})") or rows.get(name)
        if row is None:
            problems.append(f"{ARCHITECTURE_DOC}: the Service table has no row {name}")
        elif row[index] != expected_port(m["info"][name]["port"]):
            problems.append(f"{ARCHITECTURE_DOC}: {name}: Host port says {row[index]}, compose.yaml says {expected_port(m['info'][name]['port'])}")
    return problems


MEMORY_UNITS = {"m": 1, "g": 1024}
STACK_DOC = os.path.join("infra", "docker", "README.md")
MEMORY_SENTENCE = re.compile(r"The (\d+) containers of the stack have memory limits that add up to ([\d,]+) MiB")


def check_memory_of_the_stack(root):
    containers = compose_services(root)
    without = sorted(name for name, entry in containers.items() if not entry.get("mem_limit"))
    if without:
        return [f"infra/docker/compose.yaml: {name} has no mem_limit" for name in without]
    total = sum(int(entry["mem_limit"][:-1]) * MEMORY_UNITS[entry["mem_limit"][-1]] for entry in containers.values())
    said = MEMORY_SENTENCE.search(read(os.path.join(root, STACK_DOC)))
    if not said:
        return [f"{STACK_DOC}: no sentence says how many containers the stack has and what their memory limits add up to"]
    if (int(said.group(1)), int(said.group(2).replace(",", ""))) != (len(containers), total):
        return [f"{STACK_DOC}: says {said.group(1)} containers and {said.group(2)} MiB, compose.yaml has {len(containers)} containers and {total:,} MiB"]
    return []


def section(text, heading):
    match = re.search(rf"^{re.escape(heading)}\n(.*?)(?=^#{{1,{heading.index(' ')}}} |\Z)", text, re.MULTILINE | re.DOTALL)
    return match.group(1) if match else None


def table_lines(text):
    return [[cell.strip() for cell in line.strip().strip("|").split("|")]
            for line in text.splitlines() if line.startswith("|") and not line.startswith("| ---")][1:]


def flow_calls(root):
    calls = set()
    for service in FLOW_SERVICES:
        for adapter in FLOW_CALL_ADAPTERS:
            path = os.path.join(root, "backend", "services", service, "src", "adapter", adapter)
            if os.path.exists(path):
                calls |= {(service, route) for route in FLOW_CALL_ROUTE.findall(read(path))}
    return calls


def check_failure_paths(root):
    text = section(read(os.path.join(root, OBSERVABILITY_DOC)), FAILURE_PATHS)
    if text is None:
        return [f"{OBSERVABILITY_DOC}: no section {FAILURE_PATHS}"]
    problems, documented = [], set()
    counted = {request for service, request in repeatable(root) if service == "money-service"}
    for cells in table_lines(text.split(f"\n{REPEATED_SERIES}\n")[0]):
        if len(cells) != 5:
            problems.append(f"{OBSERVABILITY_DOC}: the failure path row {' | '.join(cells)} does not have 5 cells")
            continue
        caller, route = cells[0].strip("`"), cells[1].strip("`")
        documented.add((caller, route))
        for cell, column in ((cells[2], 'status="IO_ERROR"'), (cells[3], 'outcome="SERVER_ERROR"')):
            if f'uri="{route}"' not in cell or column not in cell:
                problems.append(f"{OBSERVABILITY_DOC}: the failure path of {caller} calling {route} does not name {column} with uri=\"{route}\"")
        for request in re.findall(r'request="([^"]*)"', cells[4]):
            if request not in counted:
                problems.append(f"{OBSERVABILITY_DOC}: the repeat of {caller} calling {route} names request=\"{request}\", which money-service does not count")
    calls = flow_calls(root)
    problems += [f"{OBSERVABILITY_DOC}: {caller} calls {route}, which the failure path table does not list" for caller, route in sorted(calls - documented)]
    problems += [f"{OBSERVABILITY_DOC}: the failure path table lists {caller} calling {route}, which its adapters do not" for caller, route in sorted(documented - calls)]
    return problems


def flow_step_sources(root):
    steps, reasons = set(), set()
    for service in FLOW_SERVICES:
        path = os.path.join(root, "backend", "services", service, "src", "adapter", "flow.rs")
        if not os.path.exists(path):
            continue
        text = read(path)
        steps |= set(re.findall(r'"([A-Z]+(?:_[A-Z]+)+)"', text))
        reasons |= set(re.findall(r'"([^"\n]* [^"\n]*)"', text))
    top_up = read(os.path.join(root, "backend", "services", "wallet-service", "src", "adapter", "top_up.rs"))
    failure = re.search(r"impl Failure \{(.*?)\n\}", top_up, re.DOTALL)
    reasons |= set(re.findall(r'=> "([^"]+)"', failure.group(1))) if failure else set()
    payment = read(os.path.join(root, "backend", "services", "payment-service", "src", "domain.rs"))
    refusal = re.search(r"impl RefundRefusal \{.*?pub fn as_str\(self\)[^{]*\{(.*?)\n    \}", payment, re.DOTALL)
    reasons |= set(re.findall(r'=> "([^"]+)"', refusal.group(1))) if refusal else set()
    return steps, reasons


def service_sources(root):
    paths = glob.glob(os.path.join(root, "backend", "services", "*", "src", "**", "*.rs"), recursive=True)
    paths += glob.glob(os.path.join(root, "backend", "libs", "common", "src", "**", "*.rs"), recursive=True)
    paths += glob.glob(os.path.join(root, "backend", "libs", "top-up-review", "src", "**", "*.rs"), recursive=True)
    return {path: read(path).split("#[cfg(test)]")[0] for path in sorted(paths)}


def answered_error_codes(sources):
    codes = {}
    for path, text in sources.items():
        parts = os.path.normpath(path).split(os.sep)
        owner = parts[parts.index("services") + 1] if "services" in parts else "libs"
        for form in ERROR_CODE_FORMS:
            for code in re.findall(form, text):
                if code not in FINDING_RESOLUTIONS:
                    codes.setdefault(code, owner)
    return codes


def check_error_codes(root):
    path = os.path.join(root, ERRORS_DOC)
    if not os.path.exists(path):
        return [f"{ERRORS_DOC} is missing"]
    text = read(path)
    of_services = section(text, ERRORS_OF_SERVICES)
    if of_services is None:
        return [f"{ERRORS_DOC}: no section {ERRORS_OF_SERVICES}"]
    listed = [row[0].strip("`") for row in table_lines(of_services)]
    of_gateway = [row[0].strip("`") for row in table_lines(section(text, ERRORS_OF_GATEWAY) or "")]
    sources = service_sources(root)
    answered = answered_error_codes(sources)
    literals = set(re.findall(rf'"({ERROR_CODE})"', "".join(sources.values())))
    problems = [f"{ERRORS_DOC}: {owner} answers the code {code}, which the page does not list" for code, owner in sorted(answered.items()) if code not in listed]
    problems += [f"{ERRORS_DOC}: the page lists the code {code}, which no service answers" for code in sorted(set(listed) - literals)]
    problems += [f"{ERRORS_DOC}: the page lists the code {code} twice" for code in sorted({code for code in listed if listed.count(code) > 1})]
    known = set(listed) | set(of_gateway)
    named = set(re.findall(rf"\b[45]\d\d(?: and)?,? `({ERROR_CODE})`", read(os.path.join(root, CONTRACT_DOC))))
    problems += [f"{CONTRACT_DOC}: names the code {code} next to a status, which {ERRORS_DOC} does not list" for code in sorted(named - known)]
    return problems


def check_flow_step_series(root):
    text = section(read(os.path.join(root, OBSERVABILITY_DOC)), FLOW_STEP_SERIES)
    if text is None:
        return [f"{OBSERVABILITY_DOC}: no section {FLOW_STEP_SERIES}"]
    rows = [[cell.strip("`") for cell in row] for row in table_lines(text)]
    problems = [f"{OBSERVABILITY_DOC}: the series row {' | '.join(row)} has outcome {row[2]}" for row in rows if len(row) == 4 and row[2] not in FLOW_OUTCOMES]
    problems += [f"{OBSERVABILITY_DOC}: the series row {' | '.join(row)} does not have 4 cells" for row in rows if len(row) != 4]
    rows = [row for row in rows if len(row) == 4]
    combinations = {tuple(row) for row in rows}
    if len(combinations) != len(rows):
        problems.append(f"{OBSERVABILITY_DOC}: the series table lists a combination twice")
    stated = re.search(r"at most (\d+) series", text)
    if not stated or int(stated.group(1)) != len(rows):
        problems.append(f"{OBSERVABILITY_DOC}: {FLOW_STEP_SERIES} says {stated.group(0) if stated else 'no number'}, its table has {len(rows)} rows")
    steps, reasons = flow_step_sources(root)
    listed_steps = {row[1] for row in combinations}
    listed_reasons = {row[3] for row in combinations} - {"none"}
    problems += [f"{OBSERVABILITY_DOC}: a service publishes the step {step}, which the series table does not list" for step in sorted(steps - listed_steps)]
    problems += [f"{OBSERVABILITY_DOC}: the series table lists the step {step}, which no service publishes" for step in sorted(listed_steps - steps)]
    problems += [f"{OBSERVABILITY_DOC}: a service publishes the reason \"{reason}\", which the series table does not list" for reason in sorted(reasons - listed_reasons)]
    problems += [f"{OBSERVABILITY_DOC}: the series table lists the reason \"{reason}\", which no service publishes" for reason in sorted(listed_reasons - reasons)]
    return problems


def repeatable(root):
    requests = set()
    for service in FLOW_SERVICES:
        path = os.path.join(root, "backend", "services", service, "src", "application.rs")
        if not os.path.exists(path):
            continue
        application = read(path)
        names = re.search(r"impl Repeatable \{(.*?)\n\}", application, re.DOTALL)
        requests |= {(service, name) for name in re.findall(r'=> "([^"]+)"', names.group(1))} if names else set()
    return requests


def check_repeated_series(root):
    text = section(read(os.path.join(root, OBSERVABILITY_DOC)), REPEATED_SERIES)
    if text is None:
        return [f"{OBSERVABILITY_DOC}: no section {REPEATED_SERIES}"]
    rows = [[cell.strip("`") for cell in row] for row in table_lines(text)]
    problems = [f"{OBSERVABILITY_DOC}: the repeat series row {' | '.join(row)} does not have 3 cells" for row in rows if len(row) != 3]
    rows = [row for row in rows if len(row) == 3]
    problems += [f"{OBSERVABILITY_DOC}: the repeat series row {' | '.join(row)} has answer {row[2]}" for row in rows if row[2] not in REPEAT_ANSWERS]
    if len({tuple(row) for row in rows}) != len(rows):
        problems.append(f"{OBSERVABILITY_DOC}: the repeat series table lists a combination twice")
    stated = re.search(r"at most (\d+) series", text)
    if not stated or int(stated.group(1)) != len(rows):
        problems.append(f"{OBSERVABILITY_DOC}: {REPEATED_SERIES} says {stated.group(0) if stated else 'no number'}, its table has {len(rows)} rows")
    named, listed = repeatable(root), {(row[0], row[1]) for row in rows}
    problems += [f"{OBSERVABILITY_DOC}: {service} counts the repeats of {request}, which the repeat series table does not list" for service, request in sorted(named - listed)]
    problems += [f"{OBSERVABILITY_DOC}: the repeat series table lists {request} of {service}, which its Repeatable does not name" for service, request in sorted(listed - named)]
    return problems


def cluster_volumes(root):
    volumes, problems = set(), []
    for directory, _, files in sorted(os.walk(os.path.join(root, CHARTS_DIR))):
        for file in sorted(files):
            path = os.path.relpath(os.path.join(directory, file), root)
            if os.sep + "templates" + os.sep in path and path != DATA_CLAIM_HELPER and re.search(r"volumeClaimTemplates|[pP]ersistentVolumeClaim", read(os.path.join(root, path))):
                problems.append(f"{path} claims a volume outside {DATA_CLAIM}, teach scripts/verify/check-docs.py to find it for {CLUSTER_STATE_DOC}")
    environments = os.path.join(root, ENVIRONMENTS_DIR)
    for environment in sorted(os.listdir(environments)):
        dependencies = os.path.join(environments, environment, "dependency")
        for file in sorted(os.listdir(dependencies)) if os.path.isdir(dependencies) else []:
            workload = file.removesuffix(".yaml")
            template = os.path.join(root, CHARTS_DIR, "dependency", "templates", file)
            if os.path.exists(template) and DATA_CLAIM in read(template):
                volumes.add((environment, workload, "data"))
            if re.search(r"^scratch:\n  - ", read(os.path.join(dependencies, file)), re.MULTILINE):
                volumes.add((environment, workload, "scratch"))
    return volumes, problems


def check_cluster_state(root):
    path = os.path.join(root, CLUSTER_STATE_DOC)
    if not os.path.exists(path):
        return [f"{CLUSTER_STATE_DOC} is missing"]
    volumes, problems = cluster_volumes(root)
    documented, header = set(), None
    for line in read(path).splitlines():
        if not line.startswith("|"):
            header = None
            continue
        cells = [cell.strip() for cell in line.strip().strip("|").split("|")]
        if header is None:
            header = cells
            continue
        if header != CLUSTER_STATE_COLUMNS or set(cells[0]) <= set("-: "):
            continue
        names = [re.findall(r"`([a-z0-9-]+)`", cell) for cell in cells[:3]]
        rows = {(environment, workload, volume) for environment in names[0] for workload in names[1] for volume in names[2]}
        if len(cells) != len(CLUSTER_STATE_COLUMNS) or not rows:
            problems.append(f"{CLUSTER_STATE_DOC}: the row {line[:60]} does not name an environment, a workload and a volume in {len(CLUSTER_STATE_COLUMNS)} cells")
            continue
        problems += [f"{CLUSTER_STATE_DOC}: the row of the volume {volume} of {workload} in {environment} leaves {column} empty"
                     for environment, workload, volume in sorted(rows) for column, cell in zip(CLUSTER_STATE_COLUMNS, cells) if not cell]
        problems += [f"{CLUSTER_STATE_DOC}: the volume {volume} of {workload} in {environment} has two rows"
                     for environment, workload, volume in sorted(rows & documented)]
        documented |= rows
    problems += [f"{CLUSTER_STATE_DOC}: no row for the volume {volume} of {workload} in {environment}, which {ENVIRONMENTS_DIR} gives it"
                 for environment, workload, volume in sorted(volumes - documented)]
    problems += [f"{CLUSTER_STATE_DOC}: the row of the volume {volume} of {workload} in {environment} names no volume of {ENVIRONMENTS_DIR}"
                 for environment, workload, volume in sorted(documented - volumes)]
    return problems


def check_decision_index(root, folder, records, numbers):
    problems = []
    releases = {}
    for name in records:
        number = name[:4]
        path = os.path.join(folder, name)
        if number in numbers:
            problems.append(f"{path} repeats the number of {numbers[number]}")
        numbers[number] = path
        release = (section(read(os.path.join(root, path)), "## Release") or "").strip()
        version = release.removesuffix(" (unreleased)") if folder == DECISIONS_DIR else release
        if not re.fullmatch(r"\d+\.\d+\.\d+", version):
            problems.append(f"{path} needs a release written as X.Y.Z")
        elif folder != DECISIONS_DIR and folder != os.path.join(DECISIONS_DIR, "archive", release):
            problems.append(f"{path} belongs in {DECISIONS_DIR}/archive/{release}/")
        releases[f"[{number}]({name})"] = release

    index = os.path.join(folder, "README.md")
    path = os.path.join(root, index)
    if not os.path.isfile(path):
        return problems + [f"{index} is missing"]
    for line in read(path).splitlines():
        line = line.strip()
        if not re.match(r"^\|\s*\[\d{4}\]", line):
            continue
        cells = [cell.strip() for cell in line.strip("|").split("|")]
        release = releases.pop(cells[0], None)
        if release is None:
            problems.append(f"{index}: {cells[0]} must link to one record in this folder exactly once")
        elif len(cells) < 3 or cells[2] != release:
            problems.append(f"{index}: {cells[0]} must list release {release}")
    problems += [f"{index} has no row for {name}" for name in releases]
    return problems


def check_decisions(root):
    problems, numbers, catalog = [], {}, {}
    base = os.path.join(root, DECISIONS_DIR)
    if not os.path.isdir(base):
        return [f"{DECISIONS_DIR} is missing"]
    for path, _, files in os.walk(base):
        folder = os.path.relpath(path, root)
        records = sorted(name for name in files if DECISION_RECORD.match(name))
        if folder == DECISIONS_DIR and len(records) > DECISIONS_AT_MOST:
            return [f"{DECISIONS_DIR} holds {len(records)} records and may hold {DECISIONS_AT_MOST}: "
                    f"move released records to {DECISIONS_DIR}/archive/X.Y.Z/ by release, move their index rows and update their links, see {DECISIONS_DIR}/README.md"]
        if records or folder == DECISIONS_DIR or re.fullmatch(r"archive/\d+\.\d+\.\d+", os.path.relpath(path, base)):
            problems += check_decision_index(root, folder, records, numbers)
            if folder != DECISIONS_DIR:
                release = os.path.basename(folder)
                catalog[f"[{release}](archive/{release}/README.md)"] = str(len(records))
    index = os.path.join(base, "README.md")
    if os.path.isfile(index):
        for line in read(index).splitlines():
            if not re.match(r"^\s*\|\s*\[\d+\.\d+\.\d+\]", line):
                continue
            cells = [cell.strip() for cell in line.strip().strip("|").split("|")]
            count = catalog.pop(cells[0], None)
            if count is None or len(cells) < 3 or cells[2] != count:
                problems.append(f"{DECISIONS_DIR}/README.md: check the release link and count for {cells[0]}")
        problems += [f"{DECISIONS_DIR}/README.md needs a release row for {link}" for link in catalog]
    return problems


def report(problems, message):
    if problems:
        print("\n".join(problems), file=sys.stderr)
        sys.exit(1)
    print(message)


def main():
    root = os.path.abspath(sys.argv[1] if len(sys.argv) > 1 and not sys.argv[1].startswith("-") else ".")
    write = "--write-diagrams" in sys.argv
    m, problems = model(root)
    rendered, descriptions, diagram_problems = diagrams(m)
    problems += diagram_problems
    directory = os.path.join(root, DIAGRAM_DIR)
    if write:
        os.makedirs(directory, exist_ok=True)
        for name, content in rendered.items():
            with open(os.path.join(directory, name), "w", encoding="utf-8") as handle:
                handle.write(content)
        report(problems, f"check-docs: wrote {len(rendered)} diagrams to {DIAGRAM_DIR}")
        return
    for name, content in rendered.items():
        path = os.path.join(directory, name)
        if not os.path.exists(path) or read(path) != content:
            problems.append(f"{DIAGRAM_DIR}/{name} differs from what scripts/verify/check-docs.py draws, run make diagrams")
    known = set(rendered)
    for name in sorted(os.listdir(directory)) if os.path.isdir(directory) else []:
        if name not in known:
            problems.append(f"{DIAGRAM_DIR}/{name} is not drawn by scripts/verify/check-docs.py")
    problems += check_services_doc(root, m)
    problems += check_system_reference(root, m, descriptions)
    problems += check_memory_of_the_stack(root)
    problems += check_failure_paths(root)
    problems += check_flow_step_series(root)
    problems += check_repeated_series(root)
    problems += check_error_codes(root)
    problems += check_cluster_state(root)
    problems += check_decisions(root)
    report(problems, f"check-docs: {len(rendered)} diagrams, {SERVICES_DOC}, the Service table of the system reference, {CLUSTER_STATE_DOC}, the failure paths between services, the series of the flow steps and the repeated requests and the error codes match the sources, and {DECISIONS_DIR} holds at most {DECISIONS_AT_MOST} records")


if __name__ == "__main__":
    main()
