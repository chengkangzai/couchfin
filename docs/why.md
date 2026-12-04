# Why we built Couchfin

We wanted a TV box that did three things well:

1. **Ran on hardware we already had**: a Raspberry Pi 4 behind the TV, and no new purchases.
2. **Worked with the TV remote alone**: arrows, OK and Back. No mouse, no keyboard.
3. **Made subtitles easy**: open a video with the right subtitles already on, and switch
   them while it plays. We watch with Chinese and Japanese subtitles (and our own
   language-study subtitles), so CJK text has to look right.

Before writing any code, we spent a night trying the Jellyfin clients that already run on
Linux. Each is a good app made for different hardware or a different setup, and none fit
all three goals on our Pi 4:

| Client | What we liked | Why it didn't fit our Pi 4 setup |
|---|---|---|
| [Kodi](https://github.com/xbmc/xbmc) + [Jellyfin for Kodi](https://github.com/jellyfin/jellyfin-kodi) | Very complete, and works well with remotes | Felt slow to navigate on our Pi |
| [Jellyfin Desktop](https://github.com/jellyfin/jellyfin-desktop) | The full official Jellyfin interface | It is the web interface in a browser engine; scrolling ran at about 12 fps on the Pi |
| [Switchfin](https://github.com/dragonflylee/switchfin) | Beautiful console-style UI at a smooth 60 fps | On the Pi, playback was smooth only with software decoding (~145 % CPU); its Flatpak build had no sound in our session, and our remote's Back key wasn't recognised |
| [Moonfin](https://github.com/Moonfin-Client/Moonfin-Core) | Runs on almost every platform, polished design | Menus ran at 24–37 fps on the Pi, Chinese titles showed as empty boxes, and we couldn't reach the player's subtitle menu with the remote |

These results come from one Raspberry Pi 4 with one remote, tested in December 2026.
On a stronger device, or with a different setup, these clients may work very well. Try them!

So we built a small client that does only what a remote on a TV needs, and leaves the
heavy lifting to the Pi's video hardware through mpv.
