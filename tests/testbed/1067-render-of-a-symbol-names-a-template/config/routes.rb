Rails.application.routes.draw do
  resources :posts, only: [:edit, :update]
end
