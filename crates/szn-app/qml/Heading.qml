import QtQuick
import net.sazanami.app

// A page (level 1), section (2) or panel (3) heading.
PText {
    property int level: 1
    font.pixelSize: level === 1 ? Theme.h1 : level === 2 ? Theme.h2 : Theme.h3
    font.weight: level === 1 ? Font.DemiBold : Font.DemiBold
    wrapMode: Text.Wrap
    Accessible.role: Accessible.Heading
    Accessible.name: text
}
