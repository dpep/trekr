Rails.application.routes.draw do
  get "a", to: "pages#a", as: :articles if ENV["Y"]
  resources :articles, only: :index

  resources :notes, only: :index if ENV["N"]
  get "n", to: "pages#n", as: :notes

  ENV["B"] && get("y", to: "pages#y", as: :andy)
  get "y2", to: "pages#y2", as: :andy unless ENV["B"]

  ENV["C"] and get("z", to: "pages#z", as: :andz)
  get "z2", to: "pages#z2", as: :andz

  ENV["D"] || get("o", to: "pages#o", as: :ory)
  get "o2", to: "pages#o2", as: :ory
end
