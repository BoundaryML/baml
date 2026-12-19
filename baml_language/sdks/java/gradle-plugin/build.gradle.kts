plugins {
    `java-gradle-plugin`
    `maven-publish`
    signing
    id("com.gradle.plugin-publish") version "1.3.1"
}

repositories {
    mavenCentral()
}

val bamlVersion = (project.findProperty("bamlVersion") as String?)?.takeIf { it.isNotBlank() }
    ?: "0.0.0-dev"

group = "com.boundaryml"
version = bamlVersion

tasks.withType<Jar>().configureEach {
    from(file("../../../../LICENSE")) { into("META-INF") }
}

dependencies {
    testImplementation("org.junit.jupiter:junit-jupiter:5.10.2")
    testRuntimeOnly("org.junit.platform:junit-platform-launcher")
    testImplementation(gradleTestKit())
}

val versionResourceDir = layout.buildDirectory.dir("generated/sources/baml-plugin-version")
val generateBamlPluginVersionResource by tasks.registering {
    description = "Writes baml-plugin.properties (version=<bamlVersion>) for BamlPlugin to read at runtime."
    val outDir = versionResourceDir
    val versionValue = bamlVersion
    inputs.property("bamlVersion", versionValue)
    outputs.dir(outDir)
    doLast {
        val file = outDir.get()
            .dir("com/boundaryml/baml/gradle")
            .file("baml-plugin.properties")
            .asFile
        file.parentFile.mkdirs()
        file.writeText("version=$versionValue\n")
    }
}
sourceSets["main"].resources.srcDir(generateBamlPluginVersionResource)

gradlePlugin {
    website.set("https://github.com/BoundaryML/baml")
    vcsUrl.set("https://github.com/BoundaryML/baml")
    plugins {
        create("baml") {
            id = "com.boundaryml.baml"
            implementationClass = "com.boundaryml.baml.gradle.BamlPlugin"
            displayName = "BAML Gradle Plugin"
            description =
                "Generate the typed BAML Java SDK from baml_src/ at build time and auto-manage " +
                    "the matching baml-bridge runtime (and its native engine jar) — so " +
                    "`plugins { id(\"com.boundaryml.baml\") version \"X\" }` is the whole setup."
            tags.set(listOf("baml", "llm", "codegen"))
        }
    }
}

java {
    withSourcesJar()
    withJavadocJar()
}

tasks.withType<JavaCompile>().configureEach {
    options.release.set(17)
}

tasks.withType<Javadoc>().configureEach {
    (options as StandardJavadocDocletOptions).addStringOption("Xdoclint:none", "-quiet")
    isFailOnError = false
}

tasks.withType<Test>().configureEach {
    useJUnitPlatform()
    systemProperty(
        "org.gradle.testkit.dir",
        layout.buildDirectory.dir("testkit").get().asFile.absolutePath,
    )
    testLogging {
        events("failed", "skipped", "passed")
        showExceptions = true
        showStackTraces = true
    }
}

publishing {
    publications.withType<MavenPublication>().configureEach {
        pom {
            name.set("BAML Gradle Plugin")
            description.set(
                "Gradle plugin that generates the typed BAML Java SDK from baml_src/ at " +
                    "build time and auto-manages the baml-bridge runtime + native jar.",
            )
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

    repositories {

        maven {
            name = "staging"
            val stagingDir = (project.findProperty("bamlStagingDir") as String?)?.takeIf { it.isNotBlank() }
                ?.let { file(it) }
                ?: layout.buildDirectory.dir("staging-deploy").get().asFile
            url = uri(stagingDir)
        }
    }
}

run {
    val inMemoryPgpKey = System.getenv("GPG_PRIVATE_KEY")?.takeIf { it.isNotBlank() }
    val useLocalGpg = providers.gradleProperty("bamlSign").isPresent
    val signingEnabled = inMemoryPgpKey != null || useLocalGpg
    if (inMemoryPgpKey != null) {
        signing { useInMemoryPgpKeys(inMemoryPgpKey, System.getenv("GPG_PASSPHRASE")) }
    } else if (useLocalGpg) {
        signing { useGpgCmd() }
    }
    tasks.withType<org.gradle.plugins.signing.Sign>().configureEach {
        onlyIf { signingEnabled }
    }
}
