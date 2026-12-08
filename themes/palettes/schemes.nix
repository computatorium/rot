# schemes.json as Nix data; a file of its own so that every importer shares
# one parse.
builtins.fromJSON (builtins.readFile ./schemes.json)
