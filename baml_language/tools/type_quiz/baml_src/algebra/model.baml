class Model {
    id: string,
    description: string,
    believes: map<string, (Ty, Ty) -> Relation? throws never>,
    transfers: map<string, (Knowledge) -> Knowledge throws never>,
}

function believed(model: Model?, step: Asserted) -> Relation? throws never {
    let m = model ?? return null;
    let opinion = m.believes.get(step.rule.name);
    if (opinion != null) {
        opinion(step.left, step.right)
    } else {
        null
    }
}

function transferred(model: Model?, step: Transferred, current: Knowledge) -> Knowledge?
    throws never
{
    let m = model ?? return null;
    let opinion = m.transfers.get(step.rule.name);
    if (opinion != null) {
        opinion(current)
    } else {
        null
    }
}
