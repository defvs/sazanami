import QtQuick
import net.sazanami.app

// The download window of a release (`trackIds`: the tracks chosen, empty for all).
Win { objectName: "download-window"; title: "Download"; width: 720; height: 560; function openFor(releaseId, trackIds) { show(); raise(); requestActivate(); } }
