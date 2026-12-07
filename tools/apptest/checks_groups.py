"""Checks of private groups in the app. First what a node without a group shows of them: only File → New Group… and
Join Group… (no Groups section in Settings, the Shared check box in Library folders, no group in the filter pane, no
"for" in the review window). Runs last: the steps after it make a group on bob's node and change the world."""

from driver import need

ORDER = 95
STEPS = ["groups_none"]

# What the steps hand on: the group's id, the invite link, …
S = {}


def file_menu(app):
    """The File menu, open."""
    app.js("d.closePopups(); return true;")
    app.click("menu-file")
    app.wait("the File menu", "return !!d.find('menu-new-group');")
    app.idle()


def check_groups_none(t):
    """A node without a group: the File menu's two items, and nothing else of groups anywhere."""
    app = t.app
    if _has_route(t):
        need(t.api("/api/groups").get("groups", []) == [], "bob's node has a group already")
    need(not app.js("return App.hasGroups;"), "the app thinks bob's node has a group")
    file_menu(app)
    need(app.has(name="menu-join-group"), "no Join Group… in the File menu")
    t.shoot("menu-file-groups", prepare=file_menu, views=[("light", (1440, 900)), ("dark", (800, 600))])
    app.js("d.closePopups(); return true;")
    # Settings: no Groups section; the folders' Shared check boxes.
    app.js("Nav.settingsSection('folders'); return true;")
    app.wait("the folders", "const t = d.find('folders-table'); return !!t && t.count > 0;")
    listed = app.js("return d.find('settings-tab').listed;")
    need("groups" not in listed, f"a Groups section without a group: {listed}")
    need(not app.has(name="settings-section-groups"), "a Groups item in the Settings list")
    need(app.has(name="folder-shared") and not app.has(name="folder-share"), "not the Shared check boxes")
    # The Library's filters: no group.
    app.js("Nav.home(); Nav.filtersShown = true; return true;")
    app.wait("the filter pane", "return !!d.find('filter-pane');")
    need(not app.js("return d.all().some((x) => String(x.objectName).startsWith('filter-group-') && d.shown(x));"),
         "a group in the filter pane")
    need(app.js("return d.shell().review.audiences.length;") == 1, "a group to sign for")
    return f"File menu: New Group…, Join Group…; Settings sections {listed}; Shared check boxes; no group in the filters"


def _has_route(t):
    """The node answers `/api/groups` (the backend's routes are in)."""
    try:
        t.api("/api/groups")
        return True
    except Exception:
        return False
