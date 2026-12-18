# Documentation

These guides describe the current source tree. For a released artifact, use the
documentation at its matching Git tag. The [installation guide](installation.md)
distinguishes development builds from available previews.

## Getting started

1. [Install and check compatibility](installation.md).
2. [Use the Python API or select RoomKit tools](python.md).
3. [Run an example](../examples/README.md) without credentials, then optionally
   connect your own model.
4. [Integrate the Rust crates](rust.md) if your host is written in Rust.

## Tool reference

| Guide | Topics |
| --- | --- |
| [Filesystem](filesystem.md) | Reading, discovery, revisions, writes, exact edits, structured patches, moves, copies, directories and the trash |
| [Source outlines](code.md) | Rust, Python and TypeScript symbols, signatures, ranges and parsing limits |
| [Processes and archives](processes.md) | Shell, persistent stdin/stdout, deadlines, logs and cleanup |
| [Agent-composed views](ui.md) | A2UI layouts, updates and validated user replies |
| [Checklists](checklist.md) | Shopping and packing lists with host-managed storage |
| [Calendar and reminders](agenda.md) | Read events and open reminders from independent providers |
| [Smart home](home.md) | Read states and control lights and switches with separate permissions |
| [Recipes](recipe.md) | Ingredients and step-by-step navigation with host storage |
| [Clock](clock.md) | Offline world clocks, calendar dates and time conversions |
| [Maps](maps.md) | Travel estimates with Photon and OSRM or GraphHopper |
| [Weather](weather.md) | Current conditions and local forecasts from Open-Meteo or OpenWeatherMap |
| [Automations](automations.md) | Propose scheduled skill tasks and track host-approved runs |
| [Watches](watches.md) | Check public values and weather with host approval and storage |
| [Web](web.md) | Fetching, origin policy, search providers, citations and budgets |
| [Event sources](event-sources.md) | File changes, allowlisted desktop context and the devices that come and go on the local network, for a host session |
| [Computer use](../crates/roomkit-tools-computer-use/README.md) | Native macOS window inspection and optional actions, Cua Driver for local and remote desktops |
| [Voice control of a Mac](voice-desktop.md) | Control applications and personal windows with a realtime model and a persistent cursor |
| [Realtime browser](realtime-browser.md) | Talk to a browser on macOS with RoomKit, OpenAI Realtime or Gemini Live and optional Jev checks |
| [Desktop assistance](desktop.md) | Screen capture, camera photos, clipboard, paste, selection, window in front, volume, media keys, timers and opening applications beside a person |
| [Local network](network.md) | The devices of the home network and the settings among them that deserve attention: multicast DNS, UPnP, announced names as data, optional device probes, devices that appear and leave |
| [Images](images.md) | Supported formats, preview preparation and multimodal results |
| [PDF](pdf.md) | Text, document information, scanned pages and bounds |
| [OCR](ocr.md) | Text recognition with RustO or a `llama-server`, models and positioned blocks |
| [Documentation tools](documentation.md) | Configured catalogues, lexical search, source lines and immutable snapshots |
| [Plans](plans.md) | Selectable CRUD, scoped storage, revisions and declared progress |
| [Agent delegation](agents.md) | Static/dynamic profiles, messages, follow-ups, task state and delivery |
| [Telephony](telephony.md) | Outbound calls, results, hangup, DTMF and blind transfer through a host backend |

## Prototypes

- [Outbound calls through a voice agent (French)](outbound-calls.fr.md) covers
  loopback SIP tests and setup for the local RoomKit Assistant integration.

## Maintainers

- [Contributing](../CONTRIBUTING.md): development environment and validation gates.
- [Release preparation](releasing.md): distributions and the planned first PyPI release.
- [Changelog](../CHANGELOG.md): released and unreleased behavior.

[Project overview](../README.md)
