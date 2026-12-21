# Privacy

Last changed: 21 December 2026

ZipFlight is a desktop app that keeps your flights on your own computer. This statement covers
the app, the `zf` command-line tool, the website [zipflight.org](https://zipflight.org) and the
project's pages on GitHub. The same text is in the source repository, in the app under
Settings, and on the website.

## In short

- There is no account, no telemetry, no analytics, no advertising and no crash reporting.
- Your logs, videos, tracks, notes and vehicle data stay in the library folder you chose.
- The app does not check for updates and does not contact the project.
- Two optional features use the internet. Both are off until you turn them on or set them up:
  a street map behind your tracks, and the analysis of a flight by language models.

## The app and the zf tool

Everything the app and `zf` know about your flights is kept in files on your computer: the
library folder, a small settings file in your user profile, and what the app's window
remembers (theme, units, panel sizes). None of it is sent anywhere. Removing the library
folder and uninstalling the app removes it.

### Street map (off by default)

With "Show a street map behind the tracks" switched on in Settings, map pictures are loaded
from [OpenFreeMap](https://openfreemap.org) (tiles.openfreemap.org) as you look around. That
server then receives your internet address and which area you are viewing, which tells roughly
where you fly. Your flights and tracks themselves are not sent. What OpenFreeMap does with
requests is described in its [privacy policy](https://openfreemap.org/privacy/). With the
setting off, tracks are drawn on a plain surface and no request is made.

### Flight analysis (only after you set it up)

The Analysis tab and `zf analyze` do nothing until you have installed aiSlang and Docker and
given them your own key for a model provider (Anthropic, unless you change the project). When
you then start an analysis, statistics of that flight's telemetry are sent from your computer
to that provider, together with whatever the agents ask for while they work. That can include
positions, parameters, the vehicle's description and your notes on the flight. It goes to the
provider under your own account and its terms; the ZipFlight project receives none of it. The
report is stored beside the flight in your library.

### Files you export

An exported video or MCAP file contains what you put into it, which can include the track of
the flight. Sharing the file shares that. For videos, "Leave out what tells where it was
filmed" (`--privacy` in `zf export`) leaves the take-off point off the map and drops what the
camera wrote into the file about place and time.

## The website

zipflight.org is a set of plain pages. It sets no cookies, has no analytics or tracking
scripts, no advertising and no forms, and it loads its fonts and scripts from itself.

- The app on the front page runs entirely in your browser on made-up flights. Nothing you do
  in it is sent to a server. It remembers settings such as the theme in your browser's local
  storage. If you switch on the street map there, your browser loads map pictures from
  OpenFreeMap as described above.
- The site is delivered by Cloudflare. To deliver a page and to protect the site, Cloudflare
  processes your internet address, the page you asked for and what your browser says about
  itself, and keeps logs of that for a limited time, as described in
  [Cloudflare's privacy policy](https://www.cloudflare.com/privacypolicy/). The project does
  not combine these logs with anything else and does not try to identify visitors.

## Downloads and GitHub

Installers, source code, issues and discussions are on
[GitHub](https://github.com/zipFlight/zf-cli), which handles your data under
[its own privacy statement](https://docs.github.com/site-policy/privacy-policies/github-general-privacy-statement).
What you write in an issue or discussion is public. Flight logs hold the places you fly: think
before attaching one, and cut or replace it if those places should stay private.

## Who is responsible, and your rights

The ZipFlight project is run by its maintainer. The project holds no personal data about the
people who use the app. The only personal data handled on its behalf is what Cloudflare
processes to deliver the website.

If you are in the European Union or a country with similar law, you can ask what data about
you is held, have it corrected or deleted, object to its use, and complain to your data
protection authority. To ask, or for any question about this statement, open an issue at
[github.com/zipFlight/zf-cli/issues](https://github.com/zipFlight/zf-cli/issues); say there
if you would rather continue in private.

## Changes

This statement changes when the app or the website changes what they do with data. The date
at the top says when it last changed, and the repository's history shows every change.
