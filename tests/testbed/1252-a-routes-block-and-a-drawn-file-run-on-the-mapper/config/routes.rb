Rails.application.routes.draw do
  get "up", to: "health#show"
  namespace :admin do
    resources :widgets do
      member { post :preview }
    end
  end
  constraints(lambda { |request| request.local? }) do
    resources :reports
  end
  draw :api
end
