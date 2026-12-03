import QtQuick
import QtQuick.Layouts

// An import under review.
Page {
    id: p
    title: "Import review"
    function load() { review.load(); }
    ImportReview {
        id: review
        page: p
        importId: p.args[0] || ""
        onSigned: (entry) => App.go("/release/" + entry)
        onDiscarded: App.go("/files")
    }
}
