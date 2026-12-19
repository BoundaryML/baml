plugins {
    `java-library`
    `maven-publish`
    signing
}

repositories {
    mavenCentral()
}

dependencies {
    api("org.jspecify:jspecify:1.0.0")

    testImplementation("org.junit.jupiter:junit-jupiter:5.10.2")
    testRuntimeOnly("org.junit.platform:junit-platform-launcher")
}

val bamlVersion = (project.findProperty("bamlVersion") as String?)?.takeIf { it.isNotBlank() }
    ?: "0.0.0-dev"

group = "com.boundaryml"
version = bamlVersion

tasks.withType<Jar>().configureEach {
    from(file("../../../../LICENSE")) { into("META-INF") }
}

val nativePlatform = (project.findProperty("bamlNativePlatform") as String?)?.takeIf { it.isNotBlank() }
    ?: "linux-x86_64"
val nativeLibPath = (project.findProperty("bamlNativeLib") as String?)?.takeIf { it.isNotBlank() }

val nativeJarsDir = (project.findProperty("bamlNativeJarsDir") as String?)?.takeIf { it.isNotBlank() }

fun mappedNativeLibName(platform: String): String = when {
    platform.startsWith("linux") -> "libbridge_java.so"
    platform.startsWith("macos") || platform.startsWith("darwin") || platform.startsWith("osx") ->
        "libbridge_java.dylib"
    platform.startsWith("windows") || platform.startsWith("win") -> "bridge_java.dll"
    else -> throw GradleException(
        "unknown bamlNativePlatform '$platform'; expected linux-<arch>, macos-<arch>, or windows-<arch>")
}

val nativeJar by tasks.registering(Jar::class) {
    description = "Packages the bridge_java cdylib as a natives-<platform> classifier jar."
    archiveClassifier.set("natives-$nativePlatform")
    if (nativeLibPath != null) {
        val libFile = file(nativeLibPath)
        from(libFile) {
            into("native/$nativePlatform")
            rename { mappedNativeLibName(nativePlatform) }
        }
        doFirst {
            if (!libFile.exists()) {
                throw GradleException(
                    "bamlNativeLib does not point at an existing file: ${libFile.absolutePath}")
            }
        }
    } else {
        onlyIf {
            logger.lifecycle(
                "nativeJar: skipped — no -PbamlNativeLib set. Pass " +
                    "-PbamlNativeLib=<abs path to libbridge_java.so> " +
                    "(and optionally -PbamlNativePlatform=<os>-<arch>, default linux-x86_64) " +
                    "to package the native artifact.")
            false
        }
    }
}

java {
    withSourcesJar()
    withJavadocJar()
}

tasks.withType<JavaCompile> {
    options.release.set(17)
}

tasks.withType<Javadoc> {
    (options as StandardJavadocDocletOptions).addStringOption("Xdoclint:none", "-quiet")
    isFailOnError = false
}

tasks.jar {
    archiveFileName.set("baml-bridge.jar")
}

tasks.withType<Test> {
    useJUnitPlatform()
    System.getenv("BAML_BRIDGE_PATH")?.let { systemProperty("baml.bridge.lib", it) }
    testLogging {
        events("failed", "skipped", "passed")
        showExceptions = true
        showStackTraces = true
    }
}

publishing {
    publications {
        create<MavenPublication>("maven") {
            groupId = "com.boundaryml"
            artifactId = "baml-bridge"
            version = bamlVersion

            from(components["java"])

            if (nativeLibPath != null) {
                artifact(nativeJar)
            }

            if (nativeJarsDir != null) {
                val prefix = "baml-bridge-$bamlVersion-"
                file(nativeJarsDir).listFiles()
                    ?.filter { it.isFile && it.name.startsWith(prefix) && it.name.endsWith(".jar") && it.name.contains("-natives-") }
                    ?.sortedBy { it.name }
                    ?.forEach { jar ->
                        val jarClassifier = jar.name.removePrefix(prefix).removeSuffix(".jar")
                        artifact(jar) {
                            classifier = jarClassifier
                            extension = "jar"
                        }
                    }
            }

            pom {
                name.set("BAML Java bridge")
                description.set(
                    "In-process BAML runtime for the JVM: the Java entry point into the " +
                        "bridge_java engine (encode/decode + JNI). Ships with per-platform " +
                        "native jars carrying the bridge_java cdylib.")
                url.set("https://github.com/BoundaryML/baml")
                developers {
                    developer {
                        id.set("antoniosarosi")
                        name.set("Antonio Sarosi")
                        email.set("antonio@boundaryml.com")
                        organization.set("Boundary ML")
                        organizationUrl.set("https://www.boundaryml.com")
                    }
                    developer {
                        id.set("hellovai")
                        name.set("Vaibhav Gupta")
                        email.set("vbv@boundaryml.com")
                        organization.set("Boundary ML")
                        organizationUrl.set("https://www.boundaryml.com")
                    }
                }
                licenses {
                    license {
                        name.set("Apache License 2.0")
                        url.set("https://www.apache.org/licenses/LICENSE-2.0.txt")
                    }
                }
                scm {
                    url.set("https://github.com/BoundaryML/baml")
                    connection.set("scm:git:https://github.com/BoundaryML/baml.git")
                    developerConnection.set("scm:git:ssh://git@github.com/BoundaryML/baml.git")
                }
            }
        }
    }

    repositories {

    }
}

run {
    val inMemoryPgpKey = System.getenv("GPG_PRIVATE_KEY")?.takeIf { it.isNotBlank() }
    when {
        inMemoryPgpKey != null -> signing {
            useInMemoryPgpKeys(inMemoryPgpKey, System.getenv("GPG_PASSPHRASE"))
            sign(publishing.publications["maven"])
        }
        providers.gradleProperty("bamlSign").isPresent -> signing {
            useGpgCmd()
            sign(publishing.publications["maven"])
        }
    }
}

publishing {
    repositories {
        maven {
            name = "staging"
            url = uri(layout.buildDirectory.dir("staging-deploy"))
        }
    }
}
