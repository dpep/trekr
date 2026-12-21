namespace :api do
  resources :gadgets
end
get "ping", to: "ping#show"
