plugins {
    java
}

tasks.withType<JavaCompile> {
    options.release.set(17)
}

repositories {
    mavenCentral()
}

dependencies {
    implementation(files("../../../../../sdks/java/baml_bridge/build/libs/baml-bridge.jar"))
    implementation("org.jspecify:jspecify:1.0.0")
    testImplementation("org.junit.jupiter:junit-jupiter:5.10.2")
    testImplementation("org.junit-pioneer:junit-pioneer:2.2.0")
    testRuntimeOnly("org.junit.platform:junit-platform-launcher")
}

sourceSets {
    main {
        java {
            setSrcDirs(listOf("."))
            include("baml_sdk/**")
        }
    }
    main {
        resources {
            setSrcDirs(listOf("."))
            include("baml_sdk/**/*.b64")
        }
    }
    test {
        java {
            setSrcDirs(listOf("tests"))
            val excludesFile = file("tests/compile-excludes.txt")
            if (excludesFile.exists()) {
                excludesFile
                    .readLines()
                    .map { it.trim() }
                    .filter { it.isNotEmpty() && !it.startsWith("#") }
                    .forEach { exclude(it) }
            }
        }
    }
}

tasks.withType<Test> {
    useJUnitPlatform()
    environment("BAML_BRIDGE_PATH", System.getenv("BAML_BRIDGE_PATH") ?: "")
    testLogging {
        events("failed", "skipped")
        showExceptions = true
        showStackTraces = true
    }
}
