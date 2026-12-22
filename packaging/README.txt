MEDIA VAULT — portable app
==========================

Run MediaVault.exe. No installation needed. You can keep this whole folder
anywhere (another drive, a USB stick) and copy it to back it up.

Settings (accent colour, the list of your vaults, lock options) are saved
in the "data" folder that appears next to MediaVault.exe. They contain no
passwords and no media.

Shortcuts
  Ctrl + Shift + L   Panic key: lock immediately and minimise
                     (another combination: Settings > Security)

How to update
  The app never goes online and never looks for updates. Download the new
  MediaVault-app-windows.zip yourself from the same place as this one. The
  big extra parts (web engine, video tool, models) are separate downloads;
  you keep the ones you have. Then one of these:

  In the app: Settings > About > Install an update..., and pick the zip.
    It shows which build is in it, saves and locks your vault, changes the
    files and starts again. The same button takes the extra parts. If
    something goes wrong on the way, everything stays as it was.

  By hand: close Media Vault, then unzip the download over this folder, so
    that the new MediaVault.exe replaces the old one ("Replace the files").

  Your settings (the "data" folder) and your vaults are not touched either
  way. "build.txt" says which build this is.

  After an update in the app, the version before is kept here as
  "MediaVault (previous).exe". Settings > About > Go back changes the two.
  If a new version ever doesn't open, start that file instead. An older
  version can't always open a vault that a newer one has opened; it stays
  whole and opens again with the newer version.

Going back to an older version for good
  When a new version changes a vault's library, it first keeps the old one
  in the vault's folder: meta-backups\meta-...-before-upgrade.db.enc (for
  some weeks). To open the vault with the older version again:
    1. Close Media Vault, and go back to the older version. It must be
       build 117 or newer. Older ones could take files you added since
       for unused space and remove them.
    2. In the vault's folder, rename meta.db.enc to meta-new.db.enc.
    3. Copy the newest ...-before-upgrade.db.enc out of meta-backups next
       to it, and name the copy meta.db.enc.
  What is lost: everything done since the update (folders, names, tags,
  faces). Pictures and videos added since stay in the vault; the app
  offers to put them in a folder.

If the main app ever stops working
  vault-export.exe can decrypt any vault back into normal files:
    vault-export export "D:\Vaults\Photos" "D:\Restored"
  Add --recovery to use the 24 recovery words instead of the password.
  A vault without a password opens without asking.
  FORMAT.md describes the storage format in full, and reference_decrypt.py
  is a second, independent decrypter (needs Python).

What's in the full package
  WebView2\   The app's own copy of Microsoft's web engine (draws the window
              and plays videos), so Windows updates can't change how things
              play. If it ever fails to start, the app uses the one that
              comes with Windows instead and says so in Settings.
  tools\      The video tool (ffmpeg, LGPL build; licence and source in the
              folder) for converting items and making animations. It works
              in memory: nothing decrypted is written to disk. Without this
              folder those two options are simply not available.
  tools\upscaler\
              The AI upscaler (a separate download, MediaVault-upscaler-
              windows.zip): makes pictures 4 times bigger in the viewer,
              offline, on the graphics card when it can. Real-ESRGAN for the
              whole picture, GFPGAN to also rebuild faces (GFPGAN: personal
              use only, see LICENSES.txt there). Without it the Upscale
              button just explains where to get it.
  tools\faces\
              Face recognition (a separate download, MediaVault-faces-
              windows.zip from the newest "faces-..." release): finds and
              recognises the people in your pictures, offline, on the graphics
              card when it can (personal use only, see LICENSES.txt there).
              Without it the People page just explains where to get it.
  tools\runtime\
              The part all AI models share (a separate download,
              MediaVault-runtime-windows.zip, needed once): ONNX Runtime and
              DirectML. Older model downloads brought their own copy in each
              folder; those keep working.
  tools\depth\
              3D photos (a separate download, MediaVault-depth-windows.zip):
              still pictures move gently in depth (in the viewer: the
              "3D" menu at the bottom, "Gentle 3D motion"). Depth Anything
              V2 Small, Apache-2.0, offline.
              Without it pictures show as usual.

Requirements
  Windows 10 or 11. The full package brings its own web engine. The light
  package uses the Microsoft Edge WebView2 runtime that is part of Windows 11
  and of up-to-date Windows 10.
