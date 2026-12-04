import QtQuick
import net.sazanami.app

// One line of plain text, cut with "…" when it does not fit.
PText {
    elide: Text.ElideRight
    maximumLineCount: wrapMode === Text.NoWrap ? 1 : 1000
}
