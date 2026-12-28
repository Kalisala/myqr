MyQR Swappable Frames Folder
============================

Drop custom viewfinder frames here and click "Reload" in MyQR's Frame menu!

Option 1: Quick Drop-In PNG
---------------------------
Put any transparent-center .png directly inside this folder, e.g.:
  frames/retro_gameboy.png

MyQR automatically detects the transparent center cutout, derives 9-slice
border margins so corners stay crisp while resizing, and enables pixel-art
nearest-neighbor scaling for images <= 256x256 px.

Option 2: Folder Pack (with optional frame.json & corner prop)
--------------------------------------------------------------
Create a subfolder like:
  frames/pixel_cat/
    frame.png        (border artwork with transparent center)
    paw.png          (optional anchored corner sprite, e.g., hand or mascot)
    frame.json       (optional settings)

Example frame.json:
{
  "name": "Pixel Cat Paw",
  "mode": "nine_slice",
  "slice": [6, 6, 6, 6],
  "aperture": [15, 15, 15, 15],
  "pixelated": true,
  "pixel_scale": 3.0,
  "accent": "#F472B6",
  "prop_file": "paw.png",
  "prop_anchor": "bottom_right",
  "prop_scale": 3.0,
  "prop_offset": [-4, -4]
}
