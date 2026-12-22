# MP3 test corpus

Three small files, 30 KiB in all, made for Syrp's own tests from synthetic signals. Nothing here
was downloaded or copied from another project. The generated files are released under CC0-1.0
(formula signals).

Tool: FFmpeg 6.1.1 (Ubuntu 6.1.1-3ubuntu5) with libmp3lame, flags `-fflags +bitexact
-flags:a +bitexact -map_metadata -1`.

| File | Command | Signal |
|---|---|---|
| `stereo44k.mp3` | `ffmpeg -f lavfi -i "aevalsrc=0.4*sin(2*PI*440*t)+0.2*sin(2*PI*3000*t)*sin(2*PI*2*t)\|0.3*sin(2*PI*660*t):s=44100:d=1.2" -c:a libmp3lame -b:a 128k -ar 44100 -ac 2 -id3v2_version 0 ...` | MPEG-1, 44.1 kHz stereo, 128 kbit/s, Info frame |
| `mono22k.mp3` | `ffmpeg -f lavfi -i "aevalsrc=0.4*sin(2*PI*500*t)+0.1*sin(2*PI*2500*t):s=22050:d=1.2" -c:a libmp3lame -b:a 48k -ac 1 -write_xing 0 ...` | MPEG-2, 22.05 kHz mono, 48 kbit/s, no Xing frame |
| `mono8k.mp3` | `ffmpeg -f lavfi -i "aevalsrc=0.5*sin(2*PI*300*t):s=8000:d=1.0" -c:a libmp3lame -b:a 16k -ac 1 ...` | MPEG-2.5, 8 kHz mono, 16 kbit/s, Info frame |

