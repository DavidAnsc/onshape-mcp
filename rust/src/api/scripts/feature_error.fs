function(context is Context, queries) {
    var error = undefined;
    try silent { error = getFeatureError(context, makeId(FEATURE_ID)); }
    return error == undefined ? "" : toString(error);
}
