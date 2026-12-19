"""Exercise the actual GTK host with an offline test page."""
import json
import subprocess
import sys
import time
import select

with subprocess.Popen([sys.executable, "-I", "-u", "src/services/video_linux.py",
                       "https://rust-player.localhost/ytabcdefghijk?volume=0"],
                      stdin=subprocess.PIPE, stdout=subprocess.PIPE, text=True) as host:
    try:
        def exchange(command, expected):
            print(command, file=host.stdin, flush=True)
            end = time.monotonic() + 30
            while select.select([host.stdout], [], [], max(0, end - time.monotonic()))[0]:
                line = host.stdout.readline()
                if not line:
                    break
                if line.strip() == expected:
                    return
            raise AssertionError(expected)
        exchange(json.dumps("<script>document.title=location.pathname</script>"), "/ytabcdefghijk")
        exchange("document.title='ytabcdefghijk:1234:60000:0'", "ytabcdefghijk:1234:60000:0")
        exchange("document.title='ytabcdefghijk:1234:60000:1'", "ytabcdefghijk:1234:60000:1")
    finally:
        host.kill()
