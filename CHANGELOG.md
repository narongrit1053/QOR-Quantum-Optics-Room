# Changelog

## Unreleased

- **Draw on the 2D Diagram.** *Insert* now has Rectangle, Ellipse and Line next to Text, Arrow and Dimension. Choose one and drag on the page to draw it, or click to place it. Drag the white squares of a selected shape to resize it. Under *Diagram properties* set its text, colour, fill, line, dashes, text size and whether it lies in front of or behind the optics. Lines straighten near 0°, 45° and 90°. Arrow keys nudge a shape, Ctrl+D duplicates it, Delete removes it. All of it is saved in the project, exported and undone like any edit.
- **Draw a 2D diagram without 3D parts.** *New 2D Diagram* on the start page and in the File menu opens an empty page. In the *Symbols* palette pick a symbol and click on the page to place it; it needs no part in the 3D layout. Turn it (R, or any angle), flip it (F), scale, label and duplicate it. The palette shows pictures, has a search box, and still changes the symbol of a selected part under *Change*. The page, on screen and exported, fits what you drew, without the table.
- **Draw beams by hand.** *Insert > Beam*, then drag. Set the wavelength, the width at both ends and a focus, or choose Parallel, Converging, Diverging or Focus. A beam started on the end of another one goes on from it with its size and colour, and ends snap to symbols and 45° steps. These widths are drawn as typed, not calculated.
- **Beams as wide as they are.** The 2D Diagram draws the calculated beams of the 3D layout, from the laser on, at their real 1/e² diameter times a ratio (10 at first; 1 to 200, or *Auto*), so focusing and spreading are easy to see. All beams share the ratio, and the drawing says it: "Beam width ×10". *Thin beams* above the page draws them as lines again.
- **Select several objects on the 2D Diagram.** Drag a frame on empty paper: everything completely inside it is selected. Ctrl+click adds an object or takes it out, also in the *Layers* list, Ctrl+drag adds with a frame, and Ctrl+A selects all. Move, nudge, turn, flip, duplicate or delete them together. To move a zoomed page, drag with the right or middle mouse button.
- **Groups on the 2D Diagram.** *Group* (Ctrl+G) keeps parts, symbols, shapes and text together: a click selects the whole group, a second click only that object. *Ungroup* is Ctrl+Shift+G. The 3D layout and its groups do not change.
- **Right-click menu on the 2D Diagram** for one object, several objects or the empty page.
- **Ctrl and Shift while drawing or resizing.** Ctrl gives equal sides (a square or circle) and turns lines, arrows and beams in 45° steps. Shift changes both sides equally around the centre. Both keys together do both.
- **Fixed: Delete, Duplicate and Group in the *Edit* menu acted on the 3D layout** while an object of the 2D Diagram was selected.
- **Fixed: the words in a flipped symbol were mirrored** in the 2D Diagram. They stay readable now.
- **Panels you can move and resize.** Drag a tab to another place or to the left, bottom or right panel, or right-click it. Drag the edges of the panels to resize them; double-click an edge for its usual size. The 3D Layout and the 2D Diagram each remember their own arrangement. *Window > Reset Panel Layout* puts everything back.
- **More room.** In the 2D Diagram the Symbols are now on the left, next to Layers and Pages, and the page uses the full height. In the 3D Layout the Beam profile panel is lower.
- **Fixed: a click near a slanted arrow or a dimension selected it** instead of the part under the pointer.
- **Fixed: the Parts list was empty** when LabSetup started with a project, until the first edit.

## v0.0.26

- **Fixed: updates could not finish on slow internet.** The download stopped after 2 minutes and "Try again" started from zero. There is no time limit any more, a broken download continues where it stopped (also after closing LabSetup), and the installer is checked before it starts. STEP files and catalog requests lost the 2-minute limit too; a request ends only when nothing arrives for a minute.
- **Update progress.** The update window shows a progress bar with the size, speed and time left. *Hide* lets you keep working while the toolbar button shows the percentage and then offers to install; *Cancel download* stops it and keeps the part that arrived.

## v0.0.25

- **Real outline shows only the top of each stack.** Posts, bases and clamps that stick out from under a mount or optic are left out of the 2D Diagram and the exported drawing. A clamp with nothing on it is still drawn.
- **Fixed: hidden clamps and mounts could still be clicked and framed** in the 2D Diagram. Only what is drawn reacts now, and a thin symbol is also picked a few pixels beside it.
- **Fixed: a click on empty paper did not unselect** while the 2D Diagram was zoomed in. Dragging the paper still keeps the selection. The status bar no longer keeps the name of a part after it is unselected.
- **Fixed: beam splitter cubes from the supplier catalog were drawn turned by 45°** in the symbol diagram. The faces are now square to the beam and the diagonal is the splitting face. The 3D layout and the beams were right and have not changed.
- **Beams pass behind the components in the 2D Diagram** and the exported drawing, not across them. Housings such as lasers, isolators and AOMs hide the beam; glass such as lenses, wave plates and splitter cubes shows it through. Parts lower than the beam stay under it.

## v0.0.24

- **Beams stay put until you recalculate.** Moving, turning, adding or changing parts no longer changes the beams. Out-of-date beams are dimmed in the 3D view and the 2D Diagram, with a *Beams out of date* label and a *Recalculate* button; opening a project still calculates them all. **Recalc. path** calculates only the laser behind the selected part (or the path picked in Beam profile), and **Calculate this laser** in a laser's properties does one laser, also a new one. Every calculation includes what parts block, and works in the 2D Diagram too. AI agents get `recalculate-beams`, and their beam readings say when they are out of date.
- **Rooms with 10,000 parts stay usable.** Opening, moving, dragging, undoing, selecting, calculating beams and editing in the 2D Diagram no longer slow down with every part in the room: LabSetup now compares a changed part only with its neighbours. From about 1,000 parts on, the page of the 2D Diagram is drawn in the background and appears a moment after an edit.
- **AI agents can choose 2D symbols.** The new `set-symbol` live and MCP tool sets a part's symbol in the 2D Diagram, or puts it back to Auto, as one undo step. `symbols` lists the names, and `list` shows each part's choice.
- **The 2D Diagram uses the whole canvas.** The drawing no longer sits in a strip between two empty white areas: the canvas is filled at every zoom, and the mouse wheel zooms at the pointer in smaller steps. A page with its own area shows a dashed frame where the exported page ends. The exported file is the same.
- **No clamps in the symbol diagram.** With *Symbols* on, clamps, bases and other hardware beside or below the beam are left out, in the 2D Diagram and in the exported drawing. *Real outline* still shows them, and a part you give a symbol is always drawn.
- **2D symbol "None".** Choose *None* in a part's 2D symbol list, or in the Symbols palette of the 2D Diagram, to leave the part out of the diagram and the exported drawing, with its label and mount. Beams through it stay. *Auto* (or *Hidden* in the diagram's properties) brings it back. AI agents can use it too.
- **Fixed: Aim mirror did nothing for a mirror locked to its mount**, though it said the mirror had turned. The mount now turns on its post with the mirror (or the post in its holder), every constraint stays, and the message names what turned. When nothing in the stack can turn, it says so.
- **Fixed: beams ran past the parts that stop them** in the 2D Diagram after any edit made there.

## v0.0.23

- **New LabSetup icon.** An atom array with a red L, in the style of the qSIM Laboratory logo, on the window, the taskbar, the program file and the installer.
- **Fixed: LabSetup closed at start when the graphics card chosen in Settings was not available** (for example a laptop's NVIDIA GPU while only the Intel one is active). It now starts with the automatic choice and keeps your setting, so that card is used again once it is back.
- **Fixed: the 3D view stayed on "Preparing shaders…" with anti-aliasing 2× or 8×.** Both now draw. If the graphics card reports an error, the view says so instead of waiting forever.
- **Fixed: the view froze while zooming or moving the mouse over parts.** Lighting up the part under the pointer checked every part for collisions again; now only real changes do.

## v0.0.22

- **AI agents can read the Problems list.** New `problems` and `check` live and MCP tools return the same rows as the Problems panel (collisions, blocked or clipped beams, unattached parts, parts off the table and more), filtered by kind or by part. `check` runs the check again first.
- **Arrow keys stay in the Problems list.** With the list focused, Up, Down, Home and End move through the rows instead of nudging the selected part; Esc goes back to the view. Clicking a row selects it.
- **Resizable bottom dock.** Drag the top edge of the bottom dock to make it taller or shorter.
- **Easier AI agent setup.** Settings > AI agents has *Copy setup for AI agent* (the CLI path, the MCP config and the rules for agents) and *Copy MCP config (JSON)*, plus a line showing which coding agents on this PC already have LabSetup registered.
- **Agents can place parts anywhere on a platform and detach them.** `place` takes a platform and an x, y position in platform mm, and the new `detach` frees an attached part where it stands, so it can then be moved.
- **Fixed: collisions on detailed parts.** A snug fit, such as a clamp around a post, is no longer reported as a collision, while real overlaps (from about half a millimetre on flat faces, about 1.5 mm on round parts) are still found, also between large CAD parts that were not really checked before.
- **Fixed: parts placed directly in the room** (not on a platform) were not drawn.
- **Fixed: 3D-model parts added during a session were never drawn.** A part whose model was first loaded after LabSetup started (for example a newly placed fork or amplifier) stayed invisible, even though it still counted for selection and collisions.
- **Fixed: the Report a bug button** sits above the bottom dock and no longer covers *Check again*.
- **Clearer agent errors.** Asking about a part number that does not exist now says "not found", and the `move` help explains that positions are in the platform's or the room's mm.

## v0.0.21

- **AI agents can measure the beam.** New live and MCP tools read the beam paths, a path's profile (waists, optics, tightest aperture, power and sampled widths), the beam at a point or distance, and add, rename or remove Beam Camera pins.
- **AI agents can show you things.** Switch between 3D, Top, Split and the 2D Diagram, frame a part or platform, select parts or a whole stack, and open a beam path in the Beam profile dock with its yellow outline. These take no undo step.
- **AI agents can lay out the table.** Measure between parts or points, list platform presets, add, edit or remove zones, resize the room, turn walls on or off and add a platform. Each is one undo step labelled "Agent: ...".
- **File actions ask you first.** An agent can ask to start a new project, open, save, save as or export SVG; LabSetup shows *Allow* or *Deny*, and nothing happens if you deny or don't answer in 2 minutes. You still pick the file yourself; if you cancel that window, the agent is told you cancelled.
- **AI agent activity panel.** Click the agent badge to see each request (time, tool, short arguments, ok or error). *Stop* refuses every further request ("stopped by user") until you press *Resume*; the Settings switch is unchanged.
- **Agent instructions.** Agents are told to measure the beam before saying a setup works, to use the path outline and framing to show you, and that file actions need your approval.

## v0.0.20

- **New projects start without a room.** Add one with *Room* on the Room tab; adding a door or window adds the room too. Projects that already have a room open unchanged.
- **Beam Camera replaces the Beam Profiler.** On the Beam tab, *Beam camera* opens a small camera frame of the beam: hover a beam in 3D or Top view and the probe follows it, showing the false-colour spot, its 1/e² diameter, distance from the source, peak, wavelength and power. Click (or *Pin*) to keep a point; pins are saved in the project, can be renamed and deleted, and two ticked pins are compared side by side. The old click-to-probe cards are gone; older projects still open.
- **New Beam profile dock.** The beam is drawn as a band as wide as the beam (±w along the optical path), so focuses and waists show at a glance; each waist is labelled with its size and place and its Rayleigh range is shaded. The optics sit above the plot as their own symbols, with aperture caps that turn amber above 50 % fill and red above 80 %, and a *Tightest aperture* card. Pick any path from a tree that branches at every splitter (T/R, p/s at a PBS); the shown path is outlined in yellow in the setup view, and a path under the pointer in the list is previewed dashed. A chip at each splitter switches to its other output. *Overlay all* draws every path together. Hover the plot for z, diameter, curvature and power, also marked in the view; double passes, Beam Camera pins and a power and polarization strip are shown too. The dock is taller on this tab (400 px).
- **Zones drawn on the table.** *Rect zone* and *Round zone* on the Room tab switch to Top view: drag to draw, then move or resize with handles. Zones snap to the hole grid (Alt turns snapping off) and show their size; other parts fade while you edit a zone.
- **Stacks move along their joints.** A click selects the exact part of a stack, and dragging it follows the stack: a post slides in its holder within its travel, a mount rides with it, and a holder or base moves the whole stack. Alt+click, or a second click, selects the whole stack.
- **Esc in two stages for every tool.** The first Esc cancels what the tool is doing and keeps the tool; the next Esc goes back to Select.
- **Measure.** The readout sits at the measured line, the line always shows on top of the table, and a click on a finished measurement clears it.
- **Room ribbon tab.** The Insert tab is now *Room*, with Table, Room, Zones and Parts groups.
- **Brighter symbol colours.** Black-and-white SVG export now inks coloured symbol lines too.
- **Start page.** A Settings gear next to Close; Library, Catalog and Settings open over the start page.
- **Export SVG panel.** The per-part edit buttons are gone (edit parts in the 2D Diagram instead) and the controls stay packed at the top.
- **Fixed: Aim Mirror closed the app** after every successful aim.
- **Removed: the Blueprint view.** The 2D Diagram replaces it. The View ribbon button, the Top-view toolbar button and the "Toggle Blueprint" command are gone.

## v0.0.19

- **2D Diagram workspace.** Switch between *3D Layout* and *2D Diagram* in the ribbon row (Ctrl+1 / Ctrl+2). The diagram editor lets you flip parts, edit label text and choose the label side, add notes and use several pages. Holders move with their optic when you drag it.
- **Schematic symbols.** A set of 29 approved optical symbols in colour, with lens variants, open cavity symbols and a cavity symbol that stretches to fit. *Symbols* export mode and a 2D export editor panel; your adjustments are saved in the project and can be undone. In Symbols mode the grey mount and post outline under a symbol is hidden.
- **Cleaner real-outline export.** Top-view silhouettes, a 2D symbol per part, and only the top item of each stack is drawn. A periscope no longer counts as a cavity.
- **New studio layout.** Menu bar, ribbon, status bar and Focus mode in a frameless window. Scene and Library dock on the left, Properties on the right, and Beam profile, Problems, Parts list and Compare in a bottom dock. The start page has its own minimise, maximise and close buttons.
- **Redesigned Catalog window.** Search, category filter, List or Grid view, a details panel and a *To import* list. Add parts with the + button, double-click or Enter, then press *Download & import*.
- **Catalog opens instantly.** It shows small thumbnail copies loaded in the background: the first open went from a 6 s freeze to about 0.2 s and uses about 20 MB of extra memory instead of 1 GB.
- **Faster Update catalog.** About 20 minutes instead of one to two hours, with "request N of about M, about X min left". It still waits 30 s between requests, as Thorlabs asks, names itself as LabSetup, stops at once on Cancel and never sends more than 300 requests in one run.
- **Updates now show.** The newest source wins: a finished update replaces older entries from a JSON file in the catalogs folder.
- **More reliable Download & import.** The next part downloads while the current one is processed, STEP files already downloaded are reused, Cancel really stops the work, no half-downloaded files are left behind, and the finish message lists why each failed part failed.
- **Faster diagram dragging.** Moving a symbol in 2D no longer redraws the whole diagram on every mouse move.
- **Removed: the Joint tool.** Use *Constrain* instead.

## v0.0.18

- **Setup Preflight.** One list of beam and placement problems: blocked beams, beams that fill more than 70% of an optic's clear aperture, overlapping parts, beams leaving the table, back-reflections into a laser and beam-height changes over 1 mm. Click an entry to select and frame the part. Open it from the command list or the project menu; `labsetup-cli validate --physics` prints the same list (exit code 1 on problems). Unattached parts are shown as a note, not a problem.
- **Parts List drawer.** Build the order list inside the app, with platform presets, a `stock.json` of what you already own and a to-order CSV.
- **Editable optics and four new optic parts.** Set a lens focal length (negative allowed) or a beam splitter reflect ratio in the inspector. New parts: dichroic mirror, linear polarizer, AOM (first order) and a fiber link to an output collimator.
- **Beam profile chart and fiber coupling readout,** beam height shown when you hover a beam, and **Aim Mirror**, which turns a mirror until the beam hits a chosen point (to 0.01 mm; it reports an error and leaves the mirror alone if it cannot get there).
- **Vector top-view SVG export** in the app and the CLI. The page is sized from the setup and open beam ends are clipped.
- **Compare two project versions** with *File > Compare with* or `labsetup-cli diff`: parts, platforms, beam sources and constraints.
- **DXF outline import** for custom platforms, with exclusion zones; handles open outlines by joining endpoints and mirrored (extrusion 210) drawings.
- **Quantum modes JSON export** (*File > Export Quantum Modes*, `labsetup-cli export-modes`) with a format spec (`docs/MODES-FORMAT.md`) and a QuTiP example. The AOM frequency shift is not part of the export.
- **About & Licenses dialog** with the version and third-party notices; licence texts also ship in the installer.
- **Search hint** in the parts search boxes: a comma means OR, a plus means AND.
- **Safer CSV.** The parts list and order exports no longer let a cell start with a spreadsheet formula character.

## v0.0.17

- **Fixed: beams stopped at their own mirror mount.** A beam hitting a mirror on a kinematic mount (KM05, KM100, KM200) stopped just short of the mirror after opening a project or clicking *Recalculate*. A mirror's own mount, post and base no longer block its beam.
- **Fixed: wrong post under a mount.** Stacking a post under a mount no longer pairs a metric (M4) post with an inch-thread (8-32) mount, so the parts list stays orderable.
- **Fixed: search for `lens, +` showed the whole library.** A search with an empty keyword now ignores it.
- **Fixed: saving a PNG or making thumbnails could hang** on graphics cards that don't support the fixed smoothing setting. Both now follow what your card supports.
- **Safer downloads.** Downloads (STEP files, catalog pictures, updates) only accept secure `https://` links, and part names with characters Windows doesn't allow in file names (like `"` in inch sizes) no longer break saving.
- **Locked and jointed parts stay put.** The side panel no longer moves a locked, jointed or constrained part, and the arrow keys no longer break a joint.
- **Constrain panel:** switching the second part no longer keeps the previous part's constraints.
- **Copy, paste and saved bundles near the edge of a table** no longer attach parts to holes that don't exist; they are placed free instead.
- **Custom parts inside a project:** two parts with similar names no longer overwrite each other when you reopen the project.
- **A damaged 3D model file** shows an error instead of crashing LabSetup.
- A lens with zero focal length no longer breaks the beam calculation.

## v0.0.16

- **Search for several things at once.** Separate keywords with a comma to find items that match any of them: `KM100, TR50` shows both. Works in the part library and the catalog book.
- **Narrow a search with `+`.** Join keywords with a plus to find only items that contain all of them: `post+1"` shows posts for Ø1" optics. You can mix both: `post+1", mirror`.
- **Fixed:** library searches for sizes with symbols, like `1"` or `ø1"`, found nothing.

## v0.0.15

- **Beams are solid rays.** Every laser beam is drawn as a continuous ray, including IR and UV beams (which keep their false colour).
- **Parts block the beam.** A beam now stops where it hits a part that isn't an optic (a post, a holder, a mount body, an imported part without optical ports), at the part's real shape, so a beam passing through a mount's opening still gets through.
- **Recalculate beam blocking.** Beams follow your edits instantly; which parts block them is checked after a project opens and when you click *Recalculate* next to *Beams* (also in the command list). The button lights up while blocking is out of date, and tells you how long the check took.
- **Collision warning.** Parts that overlap each other are tinted red, and a message names the first pair. Parts mounted on each other (a post in its holder, an optic in its mount) and parts that only touch don't count.
- **Fixed:** a one-frame flash of the outline colour across the whole view when a part's outline appeared.

## v0.0.14

- **Agents build like a real lab.** Two more rules for every agent: attach every part it places with constraints (no parts left floating), and lay setups out as the real experiment is built, with one beam height and real spacings, asking you when it doesn't know.
- **A LabSetup slash command.** Agents that show MCP prompts as slash commands get one for LabSetup (in Claude Code: `/mcp__labsetup__labsetup`, with what you want built). It starts the agent on your open project with the working rules.
- **More agent apps.** *Connect AI agents…* now also adds LabSetup to the Claude desktop app (not only Claude Code), Trae, opencode and Hermes Agent. Restart an agent after connecting so it loads LabSetup.

## v0.0.13

- **Any AI agent can find LabSetup.** Click *Connect AI agents…* in Settings, and coding agents on this PC (Claude Code, Codex, Gemini CLI, Antigravity, Cursor, Copilot CLI, Windsurf, Devin, VS Code) get LabSetup as a tool. Open the agent in any folder, ask it to build your setup, and it already knows how; no need to point it at `labsetup-cli` or explain the commands. Agents can also see a picture of the view.
- **Agents follow your lead.** Every agent gets the same rules when it connects: do only what you asked, use only catalog and library parts (importing a real part, never building a look-alike), ask before removing parts or downloading, and never undo your own edits.
- **Agents can place your saved bundles.** An agent can list your library bundles and drop one onto a hole in one step, instead of rebuilding the assembly part by part.
- **`labsetup-cli` works from any folder.** The installer adds LabSetup to `PATH`.

## v0.0.12

- **Group a single stack.** Ctrl+G now works when everything you selected is one stack (for example base → post holder → post → mount), and makes it a group folder. Before, it said "Select at least two parts to group".
- **Save as Bundle saves when you press Enter.** Choosing *Save as Bundle…* from the right-click menu left the name field without focus, so Enter did nothing and no bundle was saved.
- **Bundles show the whole set.** A bundle's library picture and the preview that follows the mouse while you drag it now show every part, not just the first. A dropped bundle selects all its parts.

## v0.0.11

- **Select several parts.** Ctrl+click parts in the view or in the left panel to add or remove them; Shift+click in the left panel selects a range. Delete, Lock, Hide, Isolate, Copy, Cut, Duplicate and the arrow keys act on all of them. The inspector shows the first one.
- **Groups.** Select parts and press Ctrl+G (or right-click → Group) to keep them together. A group shows as a folder in the left panel, and clicking any of its parts in the view selects the whole group; click again to pick just that part. Dragging or nudging moves the group as one rigid block, and one Ctrl+Z puts it back. Ctrl+Shift+G ungroups.
- **Save a whole assembly as a bundle.** *Save as Bundle…* now saves everything selected, or the whole group, including parts held by constraints, so a stack like base → post holder → post → mount → mirror is saved complete from any of its parts. A bundle saved from a group comes back as a group when you drop it in.

## v0.0.10

- **Version and updates in Settings.** Settings shows which LabSetup you have, with a *Check for Updates* button. When a newer version is out, the button turns into *Update*, which downloads and installs it.
- **Orbiting a selected part keeps it in view.** The camera now turns around the middle of the whole part, and *Frame Selection* fits all of it. Before, some imported parts swung out of view when you orbited them.

## v0.0.9

- **Thorlabs polarization optics from the catalog now work.** Polarizing beamsplitter cubes (such as PBS122) act as a PBS, and half- and quarter-wave plates (such as WPH10M and WPQ10M) turn the polarization, with a *Fast axis* angle in the inspector. Before, parts imported from the catalog split the beam 50/50 and left the polarization unchanged.

## v0.0.8

- **AI agents can build your setup.** Turn on *Allow AI agents to control LabSetup* in Settings, and an agent on this PC can place parts, stack posts and mounts at a beam height, and add constraints through `labsetup-cli live`. You watch each step appear, and Ctrl+Z undoes it.
- **Agents can fetch catalog parts.** An agent can search the catalog, put parts on the download list and run *Download & import*, the same list and progress you see in the Catalog window.
- **No restart after adding catalog files.** An agent can ask LabSetup to re-read the catalogs folder and the part library (`labsetup-cli live reload`).
- **Polarization.** Beams carry their polarization. Mirrors, polarizing and plain beam splitters (PBS, BS), half- and quarter-wave plates act on it, and the inspector shows it for each pass of the beam.
- **Faraday isolator.** A new library part that passes light one way and blocks the return beam.
- **Beam Profiler.** In the Top view, click a beam to drop a probe that shows the spot size, polarization and power at that point.
- **Path lengths through returning beams.** A Michelson arm now reads its true length.
- The library's right-click menu is clickable again.
- **Beams show right after opening a project.** The beam trace no longer stays empty until you edit a part.

## v0.0.7

- **Report a bug.** A bug button at the bottom right of the 3D view opens a new GitHub issue with the app version filled in.
- **Updates from inside the app.** LabSetup checks GitHub for a newer release once a day and shows an *Update* button at the top right. Click it to read what's new and install it. Turn the daily check off in the command palette (*Automatic Update Checks*), or check now with *Check for Updates*.
- **What's new.** This list opens once after each update, and any time from the command palette (*What's New*).

## v0.0.6

- **Faster Catalog window.** Catalog parts live in a local database, so the window opens without a pause, even with 20,000+ parts. The JSON files in the catalogs folder are imported in the background at startup.
- **Update catalog.** Refreshes the Thorlabs part list from thorlabs.com in the background, with thumbnails: Optomechanical Components, Fiber and Optical Elements, one request every 30 s. A full update takes one to two hours. Cancel keeps the progress for up to 7 days.
- If a section comes back empty or much smaller than last time, the catalog update is refused and the old parts are kept.
- A JSON file in the catalogs folder still overrides updated parts; the window tells you when it does.
- *Download & import list* is paused while a catalog update runs.

## v0.0.5

- **Relationships tree.** Select a part and the inspector lists only the parts linked to it by constraints or joints.
- **Product page links** for Thorlabs parts in your library.
- **Drag ghost** for parts imported from STEP.
- **Click again to deselect.**
- Fixes: a reversed slide range no longer crashes placement; Save no longer hangs when the 3D view stops answering.

## v0.0.4

- Bundles: save a set of parts to the library and place it anywhere.
- Selection lock; laser on/off toggle; a starter laser part.

## v0.0.3

- `labsetup-cli`, a command-line tool for project files.
- Constraints re-solve when you nudge or rotate a part from the keyboard.
