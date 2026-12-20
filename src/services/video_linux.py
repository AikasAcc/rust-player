"""Private GTK host for the YouTube iframe. No account data is passed here."""
import json
import sys
import gi

gi.require_version("Gtk", "3.0")
gi.require_version("WebKit2", "4.1")
from gi.repository import GLib, Gtk, WebKit2

html = json.loads(sys.stdin.readline())
soundcloud = "w.soundcloud.com/player/" in html
window = Gtk.OffscreenWindow() if soundcloud else Gtk.Window(title="Rust Player · YouTube")
window.set_default_size(640, 360)
window.set_size_request(320, 200)
view = WebKit2.WebView.new_with_context(WebKit2.WebContext.new_ephemeral())
view.get_settings().set_media_playback_requires_user_gesture(False)
window.add(view)
window.connect("destroy", Gtk.main_quit)
view.connect("enter-fullscreen", lambda *_: window.fullscreen())
view.connect("leave-fullscreen", lambda *_: window.unfullscreen())
view.connect("notify::title", lambda v, _: print(v.get_title() or ""))

def run(script):
    view.evaluate_javascript(script, -1, None, None, None, None, None)
    return True

def read_command(source, condition):
    command = source.readline()
    if not command:
        Gtk.main_quit()
        return False
    return run(command)

GLib.io_add_watch(sys.stdin, GLib.IO_IN | GLib.IO_HUP, read_command)
GLib.timeout_add(250, run, "window.checkPosition?.()")
view.load_html(html, sys.argv[1])
window.show_all()
Gtk.main()
