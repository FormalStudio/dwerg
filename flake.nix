{
  description = "Dwerg Home Manager module";
  outputs = { self }: {
    homeManagerModules.dwerg = import ./packaging/nix/home-manager.nix;
    homeManagerModules.default = self.homeManagerModules.dwerg;
  };
}
