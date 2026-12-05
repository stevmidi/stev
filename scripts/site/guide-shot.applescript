#!/usr/bin/osascript

# Takes one still for the website's guide (docs/000-architecture.md § Website);
# scripts/site/guide/README.md is the shot list: the projects and each view.
# Places the stev window at 1100×900, so every still has the same size and
# UI scale, then captures the window below its
# title bar into site/images/guide/<step>.png. Take it in the Magenta Pulse
# theme with the browser panel closed and the pointer off the window. Runs as
# a Raycast script command or from a terminal:
#
#   osascript scripts/site/guide-shot.applescript step-1
#   osascript scripts/site/guide-shot.applescript step-3 0,0,1100,400
#
# The optional crop is x,y,w,h in points inside the window's content (below
# the title bar), for a still that shows only the clip view or the arranger;
# the <img>'s width/height in site/index.html follow it (twice the points on
# a 2x screen).

# Required parameters:
# @raycast.schemaVersion 1
# @raycast.title Stev Guide Still
# silent: Raycast closes its window at once, so it is never in the still.
# @raycast.mode silent

# Optional parameters:
# @raycast.icon 📸
# @raycast.argument1 { "type": "text", "placeholder": "step, e.g. step-1" }
# @raycast.argument2 { "type": "text", "placeholder": "crop x,y,w,h (optional)", "optional": true }

# Documentation:
# @raycast.description Places the stev window and captures a still for the website's guide.

property winX : 100
property winY : 100
property winW : 1100
# Tall rather than wide: the site scales a still by its width, so height
# costs nothing, and the docked clip view gets a fixed 40% of it.
property winH : 900
# The macOS title bar, left off every still.
property titleH : 28

on run argv
	set step to item 1 of argv
	set crop to ""
	if (count of argv) > 1 then set crop to item 2 of argv

	set scriptDir to do shell script "dirname " & quoted form of POSIX path of (path to me)
	set repo to do shell script "cd " & quoted form of scriptDir & "/../.. && pwd"
	set outDir to repo & "/site/images/guide"
	set outFile to outDir & "/" & step & ".png"

	# The app's process is "Stev"; a cargo build's is "stev", and System
	# Events matches the name exactly.
	tell application "System Events"
		set stev to first process whose name is "Stev" or name is "stev"
		set frontmost of stev to true
		set position of window 1 of stev to {winX, winY}
		set size of window 1 of stev to {winW, winH}
	end tell
	# Let the window draw at its new size, and Raycast's close, before the
	# capture.
	delay 1

	if crop is "" then
		set rect to (winX as text) & "," & ((winY + titleH) as text) & "," & (winW as text) & "," & ((winH - titleH) as text)
	else
		set AppleScript's text item delimiters to ","
		set {cx, cy, cw, ch} to text items of crop
		set AppleScript's text item delimiters to ""
		set rect to ((winX + cx) as text) & "," & ((winY + titleH + cy) as text) & "," & cw & "," & ch
	end if

	do shell script "mkdir -p " & quoted form of outDir
	do shell script "screencapture -x -R" & rect & " " & quoted form of outFile
	return "Saved " & step & ".png"
end run
