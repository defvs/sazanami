package io.github.defvs.sazanami.backup

import io.github.defvs.sazanami.api.ApiJson
import io.github.defvs.sazanami.library.LibFilters
import io.github.defvs.sazanami.nav.Route
import io.github.defvs.sazanami.theme.ThemeChoice
import io.github.defvs.sazanami.theme.ThemeMode
import kotlinx.serialization.json.JsonObject
import kotlinx.serialization.json.jsonObject
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test

class BackupLogicTest {
    @Test
    fun prefsRoundTrip() {
        val p = PrefsCodec.encode(ThemeChoice(ThemeMode.Dark, dynamic = false), LibFilters(hidden = setOf("unshared", "net"), sourcesOff = setOf("public")))
        assertEquals("""{"theme":"dark","dynamic":false,"library":{"hidden":["net","unshared"],"sources_off":["public"]}}""", p.toString())
        val d = PrefsCodec.decode(p)
        assertEquals(ThemeMode.Dark, d.mode)
        assertEquals(false, d.dynamic)
        assertEquals(setOf("unshared", "net"), d.hidden)
        assertEquals(setOf("public"), d.sourcesOff)
    }

    @Test
    fun prefsMissingOrUnknownStayAsTheyAre() {
        val d = PrefsCodec.decode(ApiJson.parseToJsonElement("""{"theme":"sepia","library":{"hidden":[1,"own"]}}""").jsonObject)
        assertNull(d.mode)
        assertNull(d.dynamic)
        assertEquals(setOf("own"), d.hidden)
        assertNull(d.sourcesOff)
        val none = PrefsCodec.decode(JsonObject(emptyMap()))
        assertEquals(PrefsCodec.Decoded(), none)
    }

    @Test
    fun reportOfAPhone() {
        val r = RestoreReport.parse(
            """
            {"identity":"szn1x","fp":"ab","made":1765900000000,"app":"0.3.0","platform":"linux",
             "follows":{"added":2,"in_backup":3},"limits":{"set":1,"in_backup":1},
             "groups":[{"id":"g1","name":"Friends","role":"founder","state":"joined","added":true,"folder":null,"invites":1}],
             "invites":1,"entries":{"in_backup":10,"stored":7,"known":2,"invalid":0,"refused":1,"skipped":0},
             "blobs":{"in_backup":4,"stored":4,"left_out":false},
             "identities":[{"key":"szn1y","fp":"cd","device":"szd1z","device_fp":"ef","state":"waiting","added":true},
                           {"key":"szn1w","fp":"gh","device":"szd1v","device_fp":"ij","state":"active","added":false}],
             "settings":{"applied":["upnp"],"skipped":[{"key":"api_listen","value":"127.0.0.1:7878","why":"made on linux"}],"restart":[]},
             "folders":[{"path":"/home/a/Music","shared":true,"groups":["g1","g2"],"state":"missing"},
                        {"path":"/home/a/Rips","shared":false,"groups":[],"state":"not_restored"},
                        {"path":"/home/a/Other","shared":false,"groups":[],"state":"failed"}],
             "devices":["szd1q"],
             "prefs":{"android":{"theme":"light"}},
             "revoked":[{"device":"szd1q","device_fp":"kl","entry":"e1","kept":12,"outcome":"stored"}]}
            """.trimIndent(),
        )
        assertEquals(listOf("/home/a/Music", "/home/a/Other"), r.toPick.map { it.path })
        assertEquals(listOf("g1"), r.groupsFor(r.folders[0]))
        assertEquals(listOf("cd"), r.waiting.map { it.fp })
        assertEquals("made on linux", r.settings!!.skipped.single().why)
        assertEquals(12L, r.revoked!!.single().kept)
        assertTrue(r.prefs["android"] is JsonObject)
        assertNull(RestoreReport.parse("""{"settings":null}""").settings)
        assertNull(RestoreReport.parse("{}").revoked)
    }

    @Test
    fun settingsFoldersToPickAgain() {
        val r = RestoreReport.parse(
            """
            {"settings":{"applied":["download_embed_cover"],"restart":[],"skipped":[
              {"key":"backup_dir","value":"/storage/emulated/0/Documents/Backups","why":"missing"},
              {"key":"backup_auto","value":true,"why":"backup_auto needs backup_dir"},
              {"key":"download_dir","value":"/home/a/Music","why":"made on linux"},
              {"key":"ffmpeg","value":"/usr/bin/ffmpeg","why":"missing"}]}}
            """.trimIndent(),
        )
        assertEquals(listOf("backup_dir"), r.settingsToPick.map { it.key })
        val after = r.settingPicked("backup_dir", listOf("backup_auto"))
        assertEquals(listOf("download_embed_cover", "backup_dir", "backup_auto"), after.settings!!.applied)
        assertEquals(listOf("download_dir", "ffmpeg"), after.settings!!.skipped.map { it.key })
        assertTrue(after.settingsToPick.isEmpty())
        assertTrue(RestoreReport.parse("""{"settings":{"skipped":[{"key":"download_dir","why":"missing"}]}}""").settingsToPick.isEmpty())
        // Not set: the others (the folder to pick again is listed with the library folders).
        assertEquals(listOf("backup_auto", "download_dir", "ffmpeg"), r.notSet.map { it.key })
        assertEquals(listOf("download_dir", "ffmpeg"), after.notSet.map { it.key })
    }

    @Test
    fun stepsAfterARestore() {
        val phone = RestoreReport.parse(
            """
            {"settings":{"applied":[],"restart":[],"skipped":[
              {"key":"download_dir","value":"/storage/emulated/0/Music/Sazanami","why":"missing"}]},
             "folders":[{"path":"/storage/emulated/0/Music","shared":true,"groups":[],"state":"failed"}]}
            """.trimIndent(),
        )
        // Named, following: straight from the restore to Permissions, then the music step with the folders to pick.
        val s = phone.setupSteps(named = true, follows = 2)
        assertEquals(SetupSteps(name = false, follow = false, music = true, pickAgain = true), s)
        assertEquals(Route.SetupPermissions, s.after(Route.SetupRestore))
        assertEquals(Route.SetupMusic, s.after(Route.SetupPermissions))
        // No name, nobody followed: those steps show, empty.
        val bare = phone.setupSteps(named = false, follows = 0)
        assertEquals(Route.SetupName, bare.after(Route.SetupRestore))
        assertEquals(Route.SetupFollow, bare.after(Route.SetupPermissions))
        assertEquals(Route.SetupMusic, bare.after(Route.SetupFollow))
        // The library folders back and none to pick: the music step is left out; the tabs come after Permissions.
        val back = RestoreReport.parse("""{"folders":[{"path":"/m","shared":false,"groups":[],"state":"added"}]}""")
            .setupSteps(named = true, follows = 1)
        assertEquals(SetupSteps(name = false, follow = false, music = false, pickAgain = false), back)
        assertNull(back.after(Route.SetupPermissions))
        // No library folder in the backup: the music step as usual.
        assertEquals(SetupSteps(name = false, follow = false), RestoreReport.parse("{}").setupSteps(named = true, follows = 1))
        // No restore: every step.
        assertEquals(Route.SetupName, SetupSteps.ALL.after(Route.SetupRestore))
        assertEquals(Route.SetupFollow, SetupSteps.ALL.after(Route.SetupPermissions))
    }

    @Test
    fun status() {
        val s = ApiJson.decodeFromString(
            BackupStatus.serializer(),
            """{"auto":true,"dir":"/storage/emulated/0/Backups","keep":7,"last":{"time":5,"path":"/x","size":9,"blobs_left_out":false},
               "error":null,"copies":["/x"],"system":{"path":"/data/f","last":null,"error":"disk full","max":25000000}}""",
        )
        assertEquals(9L, s.last!!.size)
        assertEquals("disk full", s.system!!.error)
        assertNull(s.system!!.last)
    }
}
