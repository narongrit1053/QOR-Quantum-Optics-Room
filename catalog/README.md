# Catalogs

LabSetup ships no vendor catalog. You make your own: a JSON file listing the parts you use, in the format in [docs/CATALOG-FORMAT.md](../docs/CATALOG-FORMAT.md). This folder is a scratch place for those files. `*.json` and the fetch cache `.cache/` are git-ignored, so vendor data never gets committed.

To use a catalog, copy it to `%APPDATA%\LabSetup\catalogs\` (the **Open catalogs folder** button in the Catalog window opens it) and restart LabSetup.

## In the app

**Update catalog** in the Catalog window does the same as the script below, in the background: the same three sections, the same exclusions, one request per 30 s, up to 1,000 parts per request. A full update takes about 17 to 23 min; the window shows the request count and the time left. Keep working meanwhile.

- **Cancel** keeps the progress for up to 7 days. Press **Update catalog** again to resume. Progress is cached in `%LOCALAPPDATA%\LabSetup\catalog-update\`.
- The update refuses a big drop: if a section comes back empty or with fewer than 70% of its last count, the old parts are kept.
- Updated parts include thumbnail links. The window downloads the thumbnails of the listed parts (up to 500), one at a time, and caches them in `%LOCALAPPDATA%\LabSetup\thumbs\` with a small 128 px copy next to each. They are for your own viewing only.
- A finished update wins over a JSON file's entry for the same part when the update is newer than the file; otherwise the file wins. This applies to every JSON file, including your own extras: re-save a file to make its entries win again.

At startup LabSetup imports the `*.json` files in the catalogs folder into a local database, `%LOCALAPPDATA%\LabSetup\catalog.sqlite`. The database is a cache you can delete: it costs one re-import, plus one update to get the updated Thorlabs parts back.

## Thorlabs: fetch script (command line)

The command-line alternative to **Update catalog**.

[scripts/catalog/fetch-thorlabs.py](../scripts/catalog/fetch-thorlabs.py) builds `catalog/thorlabs.json` from the thorlabs.com store search. Each request returns 200 items with part number, title, category path, STEP / CAD PDF links and a thumbnail link (`image`), so a few thousand items take minutes, not days.

```powershell
python scripts/catalog/fetch-thorlabs.py
```

By default it fetches **Optomechanical Components**, **Fiber** and **Optical Elements**, and leaves out Enclosure Systems, Instrumentation Shelves, Optomechanics Kits and Optomechanics Capabilities. Pick your own sections (any breadcrumb name from the site) and exclusions:

```powershell
python scripts/catalog/fetch-thorlabs.py --section "Fiber" --section "Optical Elements" --exclude "Optical Fiber & Fiber Patch Cables"
```

How it works:

- It searches the store for the section name and keeps hits whose breadcrumb contains that section. The search stops at 10,000 hits, so for a bigger section it also searches each second-level category it found.
- `category` runs from the section down, e.g. `["Fiber", "Optical Fiber & Fiber Patch Cables", "Polarizing Optical Fiber"]`. The second entry is what the Catalog window filters on.
- Raw pages are cached in `catalog/.cache/v2/` (pages cached by older versions of the script, directly in `catalog/.cache/`, have no image fields and are not reused). If a run is interrupted, run it again: cached pages are not fetched again. Delete the folder to get fresh data.
- Expect about 30 s per 200 items: roughly 25 min for Fiber (about 9,300 search hits), longer for Optical Elements.

## Thorlabs: what is allowed

Checked 2026-11-20 on thorlabs.com:

| Source | What it says | What it means for you |
|---|---|---|
| `robots.txt` | `Crawl-delay: 30`; `Disallow: /search`; `Disallow: /*.step$`, `/*.zip$`, `/*.dxf$` | Automated tools must wait 30 s between requests (the script does), must not use the site search pages, and must not fetch STEP, ZIP or DXF files. The script and **Update catalog** read only `/graphql`, at one request per 30 s. Neither downloads STEP files. |
| [Legal → Copyright](https://www.thorlabs.com/legal) | Site texts, images, photos, videos and graphics are copyrighted; reproduction, editing or distribution without permission is prohibited. | The catalog holds part numbers, short titles, categories and links, for your own use. Don't publish or share the file, and don't add images or long product texts. Ask Thorlabs first if you want more. |

The script stores `step` and `cad_pdf` links but downloads nothing. **Download & import** in the Catalog window fetches the STEP file of each part you picked, one at a time, into `%LOCALAPPDATA%\LabSetup\downloads\`, for your own use only. You can also download a STEP file yourself (product page → CAD → **Step**) and import it with **Import STEP…** or **Import Folder into Library…**.

## Before you use the file

- LabSetup skips a file that is not valid JSON in this format and prints the reason to the console.
- The store search changes without notice. If the script stops finding items or fails, check one product page by hand before trusting the output.
- Prefer a few parts you name by hand? Write the JSON yourself in the format in [docs/CATALOG-FORMAT.md](../docs/CATALOG-FORMAT.md); the URL of any part is `https://www.thorlabs.com/item/<part>`.
