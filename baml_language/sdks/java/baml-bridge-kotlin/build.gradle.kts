import org.jetbrains.kotlin.gradle.tasks.KotlinCompile

plugins {
    kotlin("jvm") version "1.9.25"
    `java-library`
    `maven-publish`
    signing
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
    api("com.boundaryml:baml-bridge:$bamlVersion")

    api("org.jetbrains.kotlinx:kotlinx-coroutines-core:1.8.1")
    api("org.jetbrains.kotlinx:kotlinx-coroutines-jdk8:1.8.1")

    testImplementation(kotlin("test"))
    testImplementation("org.jetbrains.kotlinx:kotlinx-coroutines-test:1.8.1")
    testImplementation("org.junit.jupiter:junit-jupiter:5.10.2")
    testRuntimeOnly("org.junit.platform:junit-platform-launcher")
}

tasks.withType<KotlinCompile>().configureEach {
    kotlinOptions {
        jvmTarget = "17"
        freeCompilerArgs = freeCompilerArgs + "-Xjdk-release=17"
    }
}

tasks.withType<JavaCompile>().configureEach {
    options.release.set(17)
}

java {
    withSourcesJar()
    withJavadocJar()
}

tasks.withType<Javadoc>().configureEach {
    (options as StandardJavadocDocletOptions).addStringOption("Xdoclint:none", "-quiet")
    isFailOnError = false
}

tasks.withType<Test>().configureEach {
    useJUnitPlatform()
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
            artifactId = "baml-bridge-kotlin"
            version = bamlVersion

            from(components["java"])

            pom {
                name.set("BAML Kotlin bridge")
                description.set(
                    "Kotlin ergonomics over com.boundaryml:baml-bridge: coroutine Flow/await " +
                        "bridges for BamlStream, exhaustive fold over the Union arity family, and a " +
                        "cancellation-aware BamlCallContext scope.")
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
