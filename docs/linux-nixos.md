# Rubylight on NixOS

The repository has a flake with the host, its virtual display module and a NixOS module, for x86-64.

## Install

Add the flake to your system's and turn the service on:

```nix
{
  inputs.rubylight.url = "github:RamazanKara/Rubylight?dir=packaging/nix";

  outputs = { nixpkgs, rubylight, ... }: {
    nixosConfigurations.mypc = nixpkgs.lib.nixosSystem {
      system = "x86_64-linux";
      modules = [
        ./configuration.nix
        rubylight.nixosModules.default
        {
          services.rubylight = {
            enable = true;
            openFirewall = true;
          };
        }
      ];
    };
  };
}
```

After `sudo nixos-rebuild switch`, sign in again. The host starts with the desktop. Open
`https://localhost:47990` on the PC to set the console password and pair a device.

To stay on one release, name its tag: `github:RamazanKara/Rubylight/v8.3.1?dir=packaging/nix`. Tags from
the first release with this page have the flake. The package is built on your PC, which takes a while.

## Options

| Option | What it does |
| --- | --- |
| `services.rubylight.enable` | Installs the host, its user service and the udev rules, and turns on PipeWire, rtkit and graphics unless you turned them off |
| `services.rubylight.autoStart` | Starts the host with the desktop of a user who signs in (on) |
| `services.rubylight.openFirewall` | Opens TCP 47984, 47989 and 48010 and UDP 47998 to 48000 (off). The console's port stays closed |
| `services.rubylight.beforeSignIn` | Users whose host runs from the start of the PC, without a sign-in, for [private Gamescope games](linux-install.md#private-games-before-sign-in) |
| `services.rubylight.virtualDisplays` | Builds and loads the [virtual display](linux-vdisplay.md) module for your kernel, 6.8 or newer (off) |
| `services.rubylight.package` | The package to use |

## A server without a screen

```nix
{
  users.users.player = { isNormalUser = true; };
  programs.steam.enable = true;
  programs.gamescope.enable = true;
  services.rubylight = {
    enable = true;
    openFirewall = true;
    beforeSignIn = [ "player" ];
  };
}
```

The host of `player` then starts with the PC and streams games with Gamescope turned on, with controllers.
The module adds `player` to the group `rubylight-input` for that. Every program of this user, also over SSH,
can then type and click in the session of whoever sits at the PC. So name only a user you trust, on a PC
of your own ([what the group gives](linux-install.md#private-games-before-sign-in)). Restart the PC after you
change the list.

From another computer, reach the console through SSH: `ssh -L 47990:localhost:47990 player@server`, then open
`https://localhost:47990`.

## What differs from the other packages

- Your system's configuration decides what starts by itself, with `autoStart` and `beforeSignIn`. The console
  doesn't show its switches for that.
- Updates come with your system, not from the console. Your settings and pairings stay in your home folder.
- Second desktops and a separate Steam home for a game need programs in `/usr/bin` and don't start on NixOS.
- The capture worker with raised GPU priority isn't set up. Normal priority remains available.

## Check a change

`nix flake check ./packaging/nix` builds the package and starts the service in two virtual machines:
one with a desktop and the virtual display module, one where nobody signs in. It needs KVM.
