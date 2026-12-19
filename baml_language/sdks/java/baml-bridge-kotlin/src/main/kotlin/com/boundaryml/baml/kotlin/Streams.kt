package com.boundaryml.baml.kotlin

import baml_bridge.BamlStream
import baml_sdk.ai.stream.Done
import kotlinx.coroutines.flow.Flow
import kotlinx.coroutines.flow.flow
import kotlinx.coroutines.future.await

public fun <T> BamlStream<T>.asFlow(): Flow<T> = streamFlow { next_async().await() }

public suspend fun <T> BamlStream<T>.awaitFinal(): T = get_final_async().await()

internal fun <P> streamFlow(next: suspend () -> Any?): Flow<P> = flow {
    while (true) {
        val value = next()
        if (value is Done) {
            break
        }
        @Suppress("UNCHECKED_CAST")
        emit(value as P)
    }
}
