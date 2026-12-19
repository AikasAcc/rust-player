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
        # Load the shipping wrapper with an offline stand-in for the external API.
        from pathlib import Path
        html = Path("src/services/youtube.html").read_text().split('<script src=')[0]
        html += """<script>
        window.YT = {Player: class {
            constructor(id, opts) {
                this.seconds=0;
                setTimeout(()=>opts.events.onReady({target:this}),0);
            }
            setSize(){}
            setVolume(volume){this.volume=volume;}
            playVideo(){this.state=1;}
            pauseVideo(){this.state=2;}
            seekTo(t){this.seconds=t;}
            getCurrentTime(){return this.seconds;}
            getPlayerState(){return this.state;}
            getDuration(){return 60;}
        }};
        onYouTubeIframeAPIReady();
        </script>"""
        exchange(json.dumps(html), "ytabcdefghijk:0:60000:0")
        exchange("window.requestSeek?.(1.234)", "ytabcdefghijk:1234:60000:0")
        exchange("window.requestPause?.()", "ytabcdefghijk:1234:60000:1")
        exchange("window.requestPlay?.()", "ytabcdefghijk:1234:60000:0")
    finally:
        host.kill()
