function(context is Context, queries) {
    var allParts = qAllModifiableSolidBodies();
    var bbox = evBox3d(context, {"topology": allParts});
    return bbox;
}
