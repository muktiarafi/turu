package com.muktiarafi.turu

import com.muktiarafi.turu.models.ActivityMessage
import com.muktiarafi.turu.models.Api
import com.muktiarafi.turu.models.ScriptsView
import com.muktiarafi.turu.models.ShellAction
import java.io.File
import kotlinx.serialization.json.Json
import kotlinx.serialization.json.JsonObject
import kotlinx.serialization.json.jsonObject
import kotlinx.serialization.json.jsonPrimitive
import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Test

/**
 * The generated types (docs/NATIVE_UI_PROPOSAL.md, L4) against the views Rust writes: each model's
 * view as a fresh tab answers `GET /models/<name>` (`turu-typegen --samples`, run by the build
 * beside the types), decoded as [ModelClient] decodes it. A field renamed or retyped on one side
 * fails here, at build time, rather than on a page.
 */
class GeneratedTypesTest {
    /** As [ModelClient]: a field Rust adds that this build doesn't know isn't an error. */
    private val json = Json { ignoreUnknownKeys = true }

    private val samples = File(System.getProperty("turu.samples") ?: error("no turu.samples: run through Gradle"))

    private fun sample(name: String): JsonObject =
        json.parseToJsonElement(File(samples, "$name.json").readText()).jsonObject

    @Test
    fun scriptsViewDecodes() {
        val copy = sample(Api.scripts.name)
        assertTrue(copy["revision"]!!.jsonPrimitive.content.isNotEmpty())
        val view: ScriptsView = json.decodeFromJsonElement(Api.scripts.view!!, copy["view"]!!)
        // A fresh tab: nothing loaded.
        assertEquals(view, json.decodeFromJsonElement(ScriptsView.serializer(), copy["view"]!!))
    }

    @Test
    fun everyModelsViewDecodes() {
        val failed = mutableListOf<String>()
        var decoded = 0
        for (api in Api.all) {
            val strategy = api.view ?: continue
            val file = File(samples, "${api.name}.json")
            if (!file.exists()) {
                failed += "${api.name}: no sample"
                continue
            }
            runCatching { json.decodeFromJsonElement(strategy, sample(api.name)["view"]!!) }
                .onSuccess { decoded++ }
                .onFailure { failed += "${api.name}: ${it.message}" }
        }
        assertTrue(failed.joinToString("\n"), failed.isEmpty())
        assertEquals("a sample for every model with a view", samples.listFiles()!!.count { it.extension == "json" }, decoded)
    }

    @Test
    fun crashUploadsActivityMessageDecodes() {
        for (on in listOf(true, false)) {
            val action = json.decodeFromString(
                ShellAction.serializer(),
                """{"kind":"activity","slot":1,"message":{"type":"crash_uploads","on":$on}}""",
            )
            assertEquals(ShellAction.activity(1u, ActivityMessage.crash_uploads(on)), action)
        }
    }

    @Test
    fun shellUpdateActionDecodes() {
        val action = json.decodeFromString(
            ShellAction.serializer(),
            """{"kind":"update","update":{"checked":true,"badge":{"version":"0.5.0-beta.5","busy":null,"waiting":false,"failed":null},"page":{"app":"Turu","current":"0.5.0-beta.4","release":{"version":"0.5.0-beta.5","prerelease":true,"notesUrl":"https://example.com"},"way":"package","status":null,"installLabel":"Download & install","install":{"enabled":true,"reason":""},"onQuit":{"enabled":false,"reason":"This platform installs updates at once"},"linkLabel":"","linkUrl":"","footnote":"Checked"}}}""",
        )
        assertTrue(action is ShellAction.update)
        val update = (action as ShellAction.update).update
        assertTrue(update.checked)
        assertEquals("0.5.0-beta.5", update.badge?.version)
        assertEquals("0.5.0-beta.5", update.page.release?.version)
    }
}
