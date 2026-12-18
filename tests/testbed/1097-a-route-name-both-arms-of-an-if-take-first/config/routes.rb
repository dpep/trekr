Rails.application.routes.draw do
  if ENV["C"]
    resources :photos, only: :index
  else
    get "photos", to: "photos#index"
  end
  resources :photos, only: :index
end
