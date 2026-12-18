Shop::Engine.routes.draw do
  get "items", to: "items#index", as: :items
  resources Shop.resource
end
