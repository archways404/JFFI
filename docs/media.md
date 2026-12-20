# Capture the Windows demo

[Back to JFFI](../README.md) · [macOS gallery](gallery.md) · [Capture script](../scripts/media.py) · [Sample illustrations](../scripts/sample_art.py)

The [animated demo](screenshots/windows-demo.gif) shows the gallery, an image preview and a search for `coast`. Each frame comes from JFFI. The pauses give you time to read the interface. Use the [benchmarks](benchmarks/comparison.md) for timings.

[![Gallery, selected photo and inspector](screenshots/windows-details.webp)](screenshots/windows-details.webp)

| Gallery | Search | Preview |
| :---: | :---: | :---: |
| [![Twenty illustrations in Tides](screenshots/windows-gallery.webp)](screenshots/windows-gallery.webp) | [![Five filenames matching coast](screenshots/windows-search.webp)](screenshots/windows-search.webp) | [![Blue harbour in Quick Look](screenshots/windows-preview.webp)](screenshots/windows-preview.webp) |

## Window transparency

The demo opens **Settings → Appearance**, selects the Mint accent and the Clear preset, then turns **Frosted glass** off for one image. The app defaults to Graphite and Balanced. Both images below use the same generated background. Open either image to see the switch at full resolution.

| Frosted glass on · 38% | Frosted glass off |
| :---: | :---: |
| [![Mint and Clear selected](screenshots/windows-glass.webp)](screenshots/windows-glass.webp) | [![The off switch and solid background](screenshots/windows-solid.webp)](screenshots/windows-solid.webp) |

## Regenerate the images

Use a Windows 11 desktop at **100% display scaling** with at least 1,360 × 960 usable pixels. The controls are calibrated for the app’s default Windows interface zoom. Use a standard account with write access to Public Pictures and leave the demo window restored and untouched for the capture. The script starts a separate window and may briefly take focus.

From the repository root in PowerShell, [install the build prerequisites](development.md#build-and-test) and run the following. Python 3.14 x64 was used for these captures. The extra packages are only needed for media generation.

```powershell
python jffi.py build
$venv = Join-Path $env:TEMP ("jffi-media-" + [guid]::NewGuid())
python -m venv $venv
$python = Join-Path $venv 'Scripts\python.exe'
& $python -m pip install numpy==2.5.1 Pillow==13.0.0 windows-capture==2.0.1
& $python scripts/media.py --out "$venv\preview"
```

Check the output for loaded images, the correct selected file, five search matches, a collapsed **Drives** section and no personal information. To update the checked-in files directly, run `& $python scripts/media.py` without `--out`. Add `--stills-only` to leave the GIF unchanged.

## What gets captured

- The script generates 20 original JPEG illustrations under a new `%PUBLIC%\Pictures\Tides` folder. This gives the inspector a generic path. Other users of the PC may see those sample files during the run. The script refuses to reuse an existing folder and removes the unchanged samples on exit.
- It starts `jffi.exe --benchmark-folder <folder> --hide-drives` in a disposable profile. Only the sample folder is indexed. Sync is paused and the drive list starts collapsed. The option is limited to this interactive test mode. Your regular profile and index stay separate.
- Windows Graphics Capture reads only the identified test window. The script checks the process, caption, geometry, sidebar and transparency before saving. It composites the app’s actual alpha over a blurred version of the generated illustration. No desktop screenshot or real wallpaper is used. Windows’ own backdrop can look different.
- If a layout, theme or DPI change breaks a check, inspect the window and update [the capture coordinates](../scripts/media.py). Review the generated files before sharing. Automation cannot recognize every item that might be personal.
