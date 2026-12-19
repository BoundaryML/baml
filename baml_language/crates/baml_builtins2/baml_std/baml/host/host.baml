//baml:effects Process
//baml:trust_me_bro(suspend)
function _call_host_value<T, E>(
    handle: reflect.AnyFunction<Returns = T, Throws = E>,
    args: unknown[],
) -> T throws E {
    `
        bb0: {
            _0 = do_not_use_heap_call call_host_value(copy _1, copy _2) -> [bb1];
        }
        bb1: {
            return;
        }
    `
}

rust "baml_runtime" class Value {}
