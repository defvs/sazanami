package io.github.defvs.sazanami.groups

import io.github.defvs.sazanami.nav.Route
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Test

class AppLinksTest {
    @Test
    fun joinAndFollowLinks() {
        assertEquals(Route.GroupJoin("sazanami://join/AbC_d-1"), AppLinks.route("sazanami://join/AbC_d-1"))
        assertEquals(Route.FollowLink("sazanami://follow/szn1qq9x"), AppLinks.route("sazanami://follow/szn1qq9x"))
    }

    @Test
    fun theFirstLinkInAText() {
        val text = "Join us on Sazanami: sazanami://join/XYZ123. Or follow me: sazanami://follow/szn1abc"
        assertEquals(Route.GroupJoin("sazanami://join/XYZ123"), AppLinks.route(text))
        assertEquals(Route.FollowLink("sazanami://follow/szn1abc"), AppLinks.route("me:\nsazanami://follow/szn1abc\n"))
    }

    @Test
    fun noLink() {
        assertNull(AppLinks.route(null))
        assertNull(AppLinks.route("hello"))
        assertNull(AppLinks.route("sazanami://join/"))
        assertNull(AppLinks.route("sazanami://other/abc"))
        assertNull(AppLinks.route("https://example.com/join/abc"))
    }
}
