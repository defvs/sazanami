package io.github.defvs.sazanami.player

import io.github.defvs.sazanami.api.ApiJson
import io.github.defvs.sazanami.api.ApiResult
import io.github.defvs.sazanami.api.RawAnswer
import kotlinx.serialization.json.JsonObject
import kotlinx.serialization.json.boolean
import kotlinx.serialization.json.contentOrNull
import kotlinx.serialization.json.jsonArray
import kotlinx.serialization.json.jsonObject
import kotlinx.serialization.json.jsonPrimitive
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Test

class PreviewsTest {
    private fun t(id: Char, release: String?, held: Boolean = false, record: String? = null) = PlayerTrack(
        pcmId = id.toString().repeat(64),
        held = held,
        release = release?.let { PlayerRelease(it, record = record) },
    )

    private val a1 = t('1', "A")
    private val a2 = t('2', "A", held = true)
    private val a3 = t('3', "A")
    private val b1 = t('4', "B", record = "recB")
    private val l1 = t('5', "local-x")

    @Test
    fun aRunIsTheTrackAndTheNextOnesOfItsReleaseNotHeld() {
        val order = listOf(a1, a2, a3, b1)
        assertEquals(listOf(a1.pcmId, a3.pcmId), Previews.runFrom(order, 0))
        assertEquals(listOf(a3.pcmId), Previews.runFrom(order, 2))
        assertEquals(listOf(b1.pcmId), Previews.runFrom(order, 3))
        assertEquals(listOf(b1.pcmId), Previews.runFrom(listOf(b1, a1), 0))
    }

    @Test
    fun theRecordIsTheReleasesUnlessLocal() {
        assertEquals("A", Previews.recordOf(a1))
        assertEquals("recB", Previews.recordOf(b1))
        assertNull(Previews.recordOf(l1))
        assertNull(Previews.recordOf(PlayerTrack("0".repeat(64))))
    }

    private class Posts {
        val bodies = mutableListOf<JsonObject>()
        var answer: RawAnswer = RawAnswer(200, emptyMap(), """{"tracks":[]}""".toByteArray())

        fun post(path: String, body: String): ApiResult<RawAnswer> {
            if (path == "/api/preview") bodies += ApiJson.parseToJsonElement(body).jsonObject
            return ApiResult.Ok(answer)
        }
    }

    private val JsonObject.ids get() = this["pcm_ids"]!!.jsonArray.map { it.jsonPrimitive.content }
    private val JsonObject.replace get() = this["replace"]!!.jsonPrimitive.boolean

    @Test
    fun aTrackIsAskedForOnceWithItsRun() {
        val posts = Posts()
        val previews = Previews(posts::post)
        previews.setOrder(listOf(a1, a2, a3, b1))
        assertNull(previews.ensure(a1.pcmId))
        assertEquals(1, posts.bodies.size)
        assertEquals(listOf(a1.pcmId, a3.pcmId), posts.bodies[0].ids)
        assertEquals("A", posts.bodies[0]["record"]!!.jsonPrimitive.contentOrNull)
        assertEquals(true, posts.bodies[0].replace)
        // The next track of the run is fetched already.
        assertNull(previews.ensure(a3.pcmId))
        assertEquals(1, posts.bodies.size)
        // A held track is never asked for.
        assertNull(previews.ensure(a2.pcmId))
        assertEquals(1, posts.bodies.size)
        // Another release: a new run replaces the previews.
        previews.ensure(b1.pcmId)
        assertEquals(listOf(b1.pcmId), posts.bodies[1].ids)
        assertEquals(true, posts.bodies[1].replace)
    }

    @Test
    fun aTrackTheNodeDroppedIsAskedForAgainWithoutReplacing() {
        val posts = Posts()
        val previews = Previews(posts::post)
        previews.setOrder(listOf(a1, a3))
        previews.ensure(a1.pcmId)
        previews.request(a3.pcmId)
        assertEquals(2, posts.bodies.size)
        assertEquals(listOf(a3.pcmId), posts.bodies[1].ids)
        assertEquals(false, posts.bodies[1].replace)
    }

    @Test
    fun aRefusalIsTheNodesWordsAndIsAskedAgain() {
        val posts = Posts()
        posts.answer = RawAnswer(400, emptyMap(), """{"error":"no record holds this track"}""".toByteArray())
        val previews = Previews(posts::post)
        previews.setOrder(listOf(a1))
        assertEquals("no record holds this track", previews.ensure(a1.pcmId))
        assertEquals("no record holds this track", previews.ensure(a1.pcmId))
        assertEquals(2, posts.bodies.size)
    }

    @Test
    fun aLocalTrackHasNoRecord() {
        val posts = Posts()
        val previews = Previews(posts::post)
        previews.setOrder(listOf(l1))
        previews.ensure(l1.pcmId)
        assertNull(posts.bodies[0]["record"]?.jsonPrimitive?.contentOrNull)
    }

    @Test
    fun arrivals() {
        val a = TrackArrival.parse("""{"held":false,"size":1000,"ready":250,"seconds":3.5,"state":"arriving","x":1}""".toByteArray())!!
        assertEquals(0.25f, a.fraction)
        assertEquals(false, a.complete)
        assertEquals(1f, TrackArrival.parse("""{"held":true,"size":10,"ready":10,"state":"held"}""".toByteArray())!!.fraction)
        assertNull(TrackArrival.parse("nope".toByteArray()))
    }
}
