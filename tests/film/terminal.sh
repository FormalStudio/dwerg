#!/bin/sh
# What the terminal of the films shows.
blue='\033[34m' green='\033[32m' yellow='\033[33m' magenta='\033[35m' grey='\033[90m' off='\033[0m'
prompt="${blue}~/harbour${off} ${green}\$${off}"
printf "$prompt cat tide.rs\n"
printf "${grey}// High water comes twice a day.${off}\n"
printf "${magenta}pub fn${off} ${blue}height${off}(hour: ${yellow}f32${off}) -> ${yellow}f32${off} {\n"
printf "    ${magenta}let${off} turn = hour / ${yellow}12.42${off} * TAU;\n"
printf "    ${yellow}2.1${off} + ${yellow}1.4${off} * turn.${blue}cos${off}()\n}\n"
printf "$prompt cargo test\n"
printf "${green}   Compiling${off} harbour v0.3.0\n"
printf "${green}    Finished${off} test profile in 0.84s\n"
printf "test result: ${green}ok${off}. 12 passed; 0 failed\n"
printf "$prompt "
exec sleep infinity
