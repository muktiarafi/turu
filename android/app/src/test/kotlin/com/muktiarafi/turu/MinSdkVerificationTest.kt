package com.muktiarafi.turu

import org.junit.Assert.assertNotNull
import org.junit.Assert.assertTrue
import org.junit.Assert.fail
import org.junit.Test
import java.io.File
import java.net.JarURLConnection
import java.util.jar.JarFile

/**
 * Guards against pre-dexopt Android <10 (`minSdk = 26`) `NoClassDefFoundError` class-verification
 * crashes (Sentry TURU-ANDROID-1E).
 *
 * `proguard-rules.pro` keeps `com.muktiarafi.turu.**` for JNI, which stops R8 from outlining
 * post-API-26 framework types out of outer classes. Every API > 26 type reference must therefore
 * stay isolated inside `@RequiresApi` `ApiXX` nested helper objects or use AndroidX compat types.
 */
class MinSdkVerificationTest {
    private val forbidden = listOf(
        "OnThermalStatusChangedListener",
        "android/view/WindowInsetsController",
        "ApplicationExitInfo",
        "android/view/DisplayCutout",
        "ForegroundServiceStartNotAllowedException",
    )

    private val apiHelper = Regex("""\${'$'}Api\d+(\${'$'}|\.class$)""")

    @Test
    fun outerClassesHaveNoPostMinSdkFrameworkTypes() {
        val packagePath = "com/muktiarafi/turu"
        for (outer in listOf(
            "Thermal",
            "SlotShell",
            "SlotService",
            "TuruActivity",
            "NativeField",
            "CrashQuestion",
            "CrashReports",
            "CrashUploads",
        )) {
            val classes = loadNonApiClasses(packagePath, outer)
            assertTrue("Expected compiled class for $outer", classes.containsKey("$outer.class"))
            for ((name, bytes) in classes) {
                val pool = bytes.toString(Charsets.ISO_8859_1)
                for (symbol in forbidden) {
                    if (pool.contains(symbol)) {
                        fail("$name references post-minSdk type '$symbol'; isolate it in an @RequiresApi ApiXX object")
                    }
                }
            }
        }
    }

    private fun loadNonApiClasses(packagePath: String, outer: String): Map<String, ByteArray> {
        val loader = MinSdkVerificationTest::class.java.classLoader
        assertNotNull("Test ClassLoader was null", loader)
        val url = loader!!.getResource("$packagePath/$outer.class")
        assertNotNull("Could not locate $packagePath/$outer.class on test classpath", url)
        val result = linkedMapOf<String, ByteArray>()
        when (url!!.protocol) {
            "file" -> {
                val dir = File(url.toURI()).parentFile
                dir?.listFiles { file ->
                    file.isFile && matchesOuter(file.name, outer) && !apiHelper.containsMatchIn(file.name)
                }.orEmpty().sortedBy { it.name }.forEach { file ->
                    result[file.name] = file.readBytes()
                }
            }
            "jar" -> {
                val connection = url.openConnection() as JarURLConnection
                JarFile(connection.jarFileURL.toURI().path).use { jar ->
                    val prefix = "$packagePath/"
                    jar.entries().asSequence()
                        .filter { !it.isDirectory && it.name.startsWith(prefix) }
                        .map { it.name.removePrefix(prefix) to it }
                        .filter { (name, _) -> '/' !in name && matchesOuter(name, outer) && !apiHelper.containsMatchIn(name) }
                        .sortedBy { it.first }
                        .forEach { (name, entry) ->
                            result[name] = jar.getInputStream(entry).use { it.readBytes() }
                        }
                }
            }
            else -> fail("Unsupported classpath URL protocol: ${url.protocol} ($url)")
        }
        return result
    }

    private fun matchesOuter(fileName: String, outer: String): Boolean =
        fileName == "$outer.class" || (fileName.startsWith("$outer$") && fileName.endsWith(".class"))
}
