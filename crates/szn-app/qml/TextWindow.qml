import QtQuick
import net.sazanami.app

// A text file of a release (a log, a cue) in a window of its own.
Win { objectName: "text-window"; title: "Text"; width: 720; height: 560; function openFor(releaseId, path) { show(); raise(); requestActivate(); } }
